# CI-AND-REVIEW-BY-CHANGE-CLASS

- plan_source. Keeper item `plangraph:CI-AND-REVIEW-BY-CHANGE-CLASS`; D-7253 in `plangraph-data:router/docs/decisions-log.md:7021`; Gate-Edit D-7247.
- base commit. c4fac016f53388403c4d5daf184d54ef59524558
- card SHA-256. d812500f11b79cea12aeadbd307d712ed1841a1a19e677d91a27bd3f0f18898c
- tree SHA-256. 1b41134cfc36984c219a51680e82a39b208f2c535830278cfc1aa86ca4406dc8
- evidence_after_deploy. Compare queue entry to required-gate completion on a skills-only change before and after deployment. D-7253 cites roughly 35 minutes for PR #1437. Retain raw queue timestamps, exact heads, runner class and completed checks.

## Objective

Recognize text-only changes in both the Rust CI selector and review gate. At the pinned base `.github/workflows/tests.yml:135` forces full coverage for merge groups, and `rust/plangraph-cli/src/review_gate.rs::parse` defaults to two families. D-7253 requires a one-seat review and fast checks for the text class.

## Decision sources

- D-7253 grants one distinct non-writer family and limits fast checks to scrub, docs, changelog, skill lint and index policy. The gate edit uses D-7247, present as operator authority in `tools/new_code_decisions_index.txt`.
- Classify a nonempty changed range with both sides of replacements present as raw Git paths. Reuse the NUL-delimited diff and disable rename detection as `ci_select/command.rs::text_merge` does. Inspect base and head blob mode where a side exists. Unknown paths and types, invalid UTF-8, non-regular files, binary content, executable files, and paths identified by the Rust input/unit inventory go through current selection. A failed Git read or empty range cannot qualify.
- DEFAULT for design confirmation: root exceptions are `AGENTS.md` and the exact gate authority index. Under the named directories accept Markdown, skill eval JSON already recognized by `ci_select/selection.rs`, and the spec card and tree extensions under `docs/specs/`. Keep any further index entries in a literal list and require the decision that names each path. Preserve the protected/new-code/trailer check and file-size check as mandatory infrastructure in the existing fast jobs (`.github/workflows/tests.yml:201-315`).

## State and ownership

Use the PR merge-base to head range and the merge-group base to group head range from the event. The base-built gate recomputes the classification from Git and compares it with the selector output before accepting fast-only results. A candidate output, previous run or label cannot prove a text classification. Review applies the same check to the current base/head pair and preserves approval coverage, joined evidence, writer-family exclusion and the fix-tail rule (`review_gate.rs::check`). One-family approval over a previous text range cannot cover a candidate that adds code.

## Call paths

- `plangraph ci select` and `ci gate` share classification from `ci_select/selection.rs`. Pass actual coordinates on PR and merge-group events. Text classification must be decided before the forced-full queue branch and before any dedupe or full-run reuse. Required gate results remain explicit. Preserve normal full queue behavior and existing workflow when the class is mixed or unknown.
- `plangraph review gate` uses the same helper in `review_gate.rs::check`. Preserve documented explicit policy overrides for existing callers and do not use a branch, label or candidate result to choose automatic quorum. Update `docs/REVIEW-METHOD.md`.
- In `.github/workflows/tests.yml` keep the existing base-policy bootstrap and wire text proof across select and rollup. Use existing scrub/changelog-docs/new-code-lang jobs and the existing `tools/skill-rules.py lint` on the text path. Gate mixed deployment on base support. Where the protected base lacks classification, run the existing suite policy until the new base is active.

## Reuse

Reuse `ci_select/selection.rs::is_text`, the existing suite output order and base-build mechanism, and `review_gate.rs::covers_current_range` plus `review_join::approval_families`. Read the same Git range independently in each caller.

## Tests

- `change_class_selects_fast_jobs_on_pr_and_queue` drives both CI verbs for PR and merge-group coordinates. A skills-only change shows every suite off and requires the real fast results; missing lint or a forged text output with a code change fails the rollup. At base the merge group requires full.
- `change_class_rename_or_mixed_range_retains_full_queue` drives the same commands after renaming Rust into docs and with a single code edit beside a skill. Queue runs full in both cases and the PR retains normal selection. Include index-only and executable controls.
- `change_class_review_gate_requires_one_for_text_and_two_for_code` drives the normal gate with a single passing non-writer approval. It accepts a covered skills-only range and refuses a code or rename range and a writer-family vote. Base refuses the first case by default.

## Non-goals

Changes to strict tiers, CI reuse, merge-queue configuration, review fix-tail ceilings and release policy are outside this item. Keep the suite and approval rules for other classes.

## Acceptance

Run the card test target and verify the workflow job graph on PR and merge-group events once the protected base carries the classifier. Sequence any workflow edit after PR #1480, already included at this base. Confirm the default path list before dispatch and attach an observed queue run after deployment.
