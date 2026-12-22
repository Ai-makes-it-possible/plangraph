# LE-SPEC-RUN-COPIES-PRIVATE-HOST-NAMES-SCRUB-ONLY-AT-PUSH

- plan_source. Original pipeline-plan-1110 batch brief for this item, SHA-256 8a5d6add5d24f82479ab29b4dd81678f017bc6a88f971cc41a030ecaeb29482e.
- base commit. b4d87d161981e440dbc4c97ada4ea11dca9828a1
- card SHA-256. 620359ef03a9edf7577b25ae19afd742d6dcec77c797f2f657970c613665ccdc
- tree SHA-256. 8ae0771e8a03d6a4321b49c09feb78f692f314c12c8b560e5e552350a768ad89
- evidence_after_deploy. Attach the spec author's zero-hit line for the three named files and a fast-check refusal from a fixture host with a synthetic word list.

## Objective

Run the host-word public scrub over the author's three spec files before design review and include matching coverage in direct fast checks on the committed candidate.

## Decision sources

- D1. The previous author named a host from the supplied brief. The current hand-authored contract at `skills/spec-creation/SKILL.md:37` requires a public scrub before push, after describing the three files, but its example scans commits and supplies no host list. Require role names in brief text and in specs. Require the three-file check before design review and quote its summary in the author report.
- D2. `rust/plangraph-cli/src/spec/render.rs:31` opens the three local files and lines 83–88 emit the shared packet and three briefs. Carry the author pre-review check in the renderer path. Bind it to the exact bytes read for rendering and gate review handoff, with Q1 resolving how this is exposed to offline readers.
- D3. `rust/plangraph-cli/src/fast_checks.rs:181` is the CLI execution path and line 266 selects its default base. The separate native writer hook invokes a Python scrub at `rust/pg-spawnd/src/head_gate.rs:169` on the recorded base. `tools/preflight.py:672` resolves a default list for its own Python preflight. Direct fast-check receipts currently do not establish that same coverage. Use the first item's Rust scanner and word-list resolver from both new entry points, keeping the native gate and staged check in that item's scope.
- D4. The installed public push hook validates explicit configuration and resolves the default list at `tools/hooks/pre-push:542`. Match that public-host configuration, including validation of explicitly supplied values and suitable default permissions. Direct spec and fast-check paths have no private remote authority to suppress the list. A missing default retains public patterns with an explicit coverage notice under Q2. No list is used in hosted CI.
- D5. Implement after the two preceding specs. This item owns fast-check and spec entry points, receipt changes and its own source map. Map each new command and test source in the source fragment. The first item owns shared scanner, list resolution, capability registration and shared CI, hook and native writer documentation. Keep the other receipt and whole-workspace checks required by the existing fast-check budget and landing specs.

## State and ownership

- For the author, select exactly the Markdown, card and tree for the requested item. Resolve them inside the repository spec directory with the same checks as render. Scan the local bytes even before the files are committed. Use the already recorded implementation base for path membership. In the pre-review path, consume the same snapshot for validation, scrub and brief generation so a changed file cannot use a previous green result. Failure returns a refusal without publishing a review packet.
- For checks eligible to mint a success receipt, pin the candidate HEAD and comparison base already used by the CLI. Use the first item's protected upstream tracking base for the exact path reference rule, independently of file selection and red replay. Scan committed input before an affected test or a normal or lane receipt can report success. Record the rule, location and whether the private-word check ran, with the shared redaction behavior. Keep the existing receipt schema's required checks and bind scrub evidence to the same exact head. Add a scrub result field or step under Q3. The merge-candidate checks keep their existing receipt requirements. No green result can supersede a refusal. Existing missing-list behavior on unmanaged hosts is subject to Q2.
- Never include word-list values or its path in evidence. Record one summary per scan. A spec author failure leaves the three files available to edit and repeat. A fast-check refusal leaves no new green receipt.

## Call paths

- E1. Author and design-review preparation. Replace the pre-push-only instruction in `skills/spec-creation/SKILL.md` with the mandatory author check and add the equivalent renderer entry at `rust/plangraph-cli/src/spec/mod.rs:12`. Use the existing file resolution and card/tree validation in `rust/plangraph-cli/src/spec/render.rs:21`. A renderer or operator check for offline packaging has the behavior selected in Q1. A successful author report quotes the shared scrub summary for these three files.
- E2. Direct fast-check CLI. Add the named scrub step before result publication from `rust/plangraph-cli/src/fast_checks.rs:181`. Resolve the local host list in the execution environment that checks the head, including the owned worktree and remote execution path. The receipt corroborates scrub for the same candidate and base. The explicit planning, receipt-query and receipt-export modes keep their current behavior. Cover both normal and exact-head owned check routes. Preserve lane and candidate command policy without starting tests on no-test routes.

## Reuse

- R1. Serves B1. Reuse the existing render file checks at `rust/plangraph-cli/src/spec/render.rs:92`, and share the first item's proposed Rust API for scanning an explicit file set. Keep spec directory and digest validation in the existing renderer.
- R2. Serves B2. Use `rust/plangraph-cli/src/fast_check_gate.rs:24` for existing affected-range inputs and existing owned worktree checks from `rust/plangraph-cli/src/fast_checks.rs:325`. Use the common scanner for host word-list configuration and the tracking base resolver. Receipt rule changes, where required, belong with the contract in `rust/worker-core/src/fast_check_stamp/landing_gate.rs`.
- R3. Serves B1, B2. Keep the spec tool instructions at `docs/spec-tools.md` and the fast-check instructions at `docs/native-codex-writer.md` in sync. The first item owns shared edits to the latter page, including the receipt behavior used here. Include the associated receipt and author workflow documentation and the new-target mappings.

## Questions

- Q1. Should rendering always require a host scan? Default: keep standalone packaging available; require the new author scrub entry through the skill and require the renderer's explicit design-review mode to scrub the same in-memory snapshot before returning the review brief. Alternative: require the scrub for all render invocations after updating offline fixtures and tooling. Both enforce a gate before handing off a design review.
- Q2. What should a missing default list do in a spec author run and in fast checks? Default: refuse pre-review spec author checks with a named configuration failure, and preserve public-only fast checks with a visible inactive-list notice when no list is configured. Alternative: require the list for both managed author and managed writer checks, leaving public-only manual use explicit. An explicitly selected unreadable or invalid list refuses in both options.

- Q3. How should the exact-head receipt carry scrub coverage? Default: add a named result to the existing diagnostic step results and require it for receipts produced by the updated local gate. Alternative: add an explicit coverage field with protected versioned validation if old receipt readers need a rollout window. Both preserve existing required checks and atomic publication.

## Tests

- X1. E1, changed. cargo target spec_tools::spec_author_scrubs_exactly_three_files_before_review. Asserts B1's author and review preparation behavior. Changed file `rust/plangraph-cli/tests/spec_tools.rs`. Stage three uncommitted spec files, place a synthetic private word in each in turn and verify refusal before a review brief. Change the bytes between attempts and verify the refusal follows the current snapshot. A sibling file does not count. Check missing, unreadable and valid list cases as ruled. The clean run quotes the three-file summary.
- X2. E2, changed. cargo target fast_checks_public_scrub::host_word_refusal_prevents_green_receipt. Asserts B2's direct fast-check behavior. New file `rust/plangraph-cli/tests/fast_checks_public_scrub.rs`. Commit a synthetic private word with a host list present. Drive the production CLI with a divergent clean checkout and verify the checked candidate refuses, names the rule, and gets no green receipt. Exercise a clean candidate and the explicit/missing-list behavior selected in Q2. Use the existing test fixture support for subprocess and temp repository setup.
- X3. E2, changed. cargo target fast_checks_lane_gate::lane_scrub_precedes_exact_head_receipt. Asserts B2's no-test route and receipt behavior. New file `rust/plangraph-cli/tests/fast_checks_lane_gate.rs`. Drive the production owned lane CLI with a refusing head and successful stubbed workspace checks. Assert scrub before receipt and no test child. Re-run the clean fixture and verify the receipt records the checked head and the named scrub outcome.

Keep the owned and foreign-worktree fixture paths covered when the scanner script marker disappears. Adjust the selector, its direct fixture inputs and the existing lane and receipt tests alongside the Rust entry point. A checkout without the tracked Plangraph gate still follows existing foreign-repository behavior.

On landing, existing specs and receipts stay readable, running checks keep their pinned inputs, units pick up the CLI on normal rollout, and open PRs obtain new scrub evidence on their next required fast check or review preparation.

- X4. E2, changed. cargo target pg_worker_core::landing_requires_current_scrub_result. Asserts B2's result. Changed file `rust/worker-core/src/fast_check_stamp/landing_gate.rs`. Extend the existing receipt-policy unit tests. Require same-head scrub coverage on new lane receipts and reject a missing or failed required result. Preserve the formatting, lint, document and budget checks. Candidate receipt policy stays separate.

## Non-goals

- Changes to match rules, exemptions, or the pushed-ref selection. The earlier item owns those. No new private data in plan sources, receipts, fixtures, or hosted CI.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | An author sees the scrub result for all three files before design review, and failed bytes cannot be rendered for a review. | X1 |
| B2 | E2 | A host-word hit refuses the changed committed head before a green receipt, and the clean exact head records its coverage. | X2 X3 X4 |

Run the card commands serially. Attach a live author summary and a synthetic host-list fast-check receipt or refusal for the same installed revision.
