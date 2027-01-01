# CITED-DECISIONS-EXIST-ON-MAIN

- plan_source. Supplied item plangraph:CITED-DECISIONS-EXIST-ON-MAIN, priority 8, review tier standard. SHA-256 5550e10343755ce82ed72d735fb68b7aab0c769e3cdc97914fa112acba2a1f68 of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. 02581c20ef55c6922aebe9d9d188d3897b32a6ca58ff1c6da0326002b34a9346
- tree SHA-256. 5fedb0f04ff3a41cf3f6515161c94bea0703fc38d1a72f0f878380ebeff85b65
- evidence_after_deploy. After authorized rollout, retain the first controller admission receipt, the data-repository required-check results for row preservation, and the controller findings receipt. Offline fixtures are the correction-round evidence target.

## Objective

Enforce cited decisions at admission, preserve all protected decision rows, and flag delayed publication.

## Decision sources

Use `rust/plangraph-cli/src/land/finish_row.rs::table_row` and `rust/plangraph-cli/src/land/go_publish_snapshot.rs::decision_snapshot`. A row starts with the first table cell `D-` plus a positive decimal integer, with surrounding cell whitespace allowed and no leading zero. Match the complete ID. A second row with the same ID is invalid even if byte-identical. Preserve each protected row line byte for byte, independent of row order.

Fetched main 43b11372 retains the queue admission and decision snapshot boundaries from the recorded base.

## State and ownership

Public CI keeps its existing trailer authorization when the private ledger is unconfigured. In deployments with a configured protected ledger, the Rust policy validates citations as well. The controller always checks the governed Git trailers Gate-Edit, Python-Edit, Test-Removal and GO before arming. Resolve both candidate SHAs from the configured candidate origin, with a bounded fetch of its protected base and pull-request head into private temporary refs, comparing the objects to the forge pins. Refuse missing, moved, shallow or unreadable ranges. Enumerate base..head including side commits, use Git trailer parsing, require every governed citation to identify an exact row in one pinned decisions-main snapshot, and preserve existing authorization and final forge pin checks. Citation-free ranges need no ledger. Additive ledger comparison refuses a removed, edited or duplicate row, including an attempt to replace its ID.

## Call paths

Put the reusable parser and append-only comparison in pg-policy and call it from `queue_admit.rs::run_hooked` before a new preview or apply can pass. Forward explicit `--data-repo` from `land_queue`; `queue admission refused: cited_decisions: …` maps in `land_queue/send.rs::send` to waiting `cited_decisions`, with no enqueue receipt. Preserve existing queued readback and deployment refusals. Add the Rust protected-base versus proposed-tree check to the data repository’s required PR checks in its authorized checkout. Add a controller oversight input for open decision-row PRs. Read proposed row additions and forge creation age and mergeability, emit one findings-inbox line keyed by repository and PR for a confirmed conflict or age over 60 minutes, and update/dedupe that finding across polls. Unknown forge data is an observation error, never a clean read.

- E1. Controller queue admission and Rust citation check.
- E2. Rust append-only check for the data repository required PR workflow.
- E3. Controller oversight findings inbox.

## Reuse

Use `decision_ledger/transfer.rs` for the protected-main read and `finish_row.rs::DECISIONS_LOG` for its path. Follow the signals and inbox publication in `oversight/checks/mod.rs` and `docs/operations/oversight-inbox.md`. Frozen Python is unchanged.

## Tests

- X1. E1, changed. cargo target deploy_guard_core::queue::queue_admission_binds_head_and_overdue_deployment. Asserts B1's observable result. Use a local bare decisions origin with protected main and a local candidate origin with trailer-bearing commits; make the fake forge advertise those actual SHAs. Cover absent, ambiguous and unreadable rows, unreadable or moved range, valid row, prose-only ID, and unchanged queued readback.
- X2. E2, changed. cargo target cited_decisions::append_only_from_pinned_revisions. Asserts B2's observable result. Create base and candidate trees in a disposable repo. Prove drops, edits and duplicates fail and a row addition passes through the Rust CLI.
- X3. E3, changed. cargo target plangraph_cli::oversight::checks::decision_prs::tests::a_conflicted_or_stale_row_pr_is_reported_once. Asserts B3's observable result. Use a synthetic clock and forge responses for a conflicted row PR at 61 minutes, a clean stale PR, a fresh clean PR, and an unreadable result.

Use the card command in the implementation checkout. Record the selected test count, red on the base, and green on the implementation. Offline fixtures use synthetic inputs.

## Non-goals

Decision authorship and protected branch settings retain their existing ownership. The data-repository workflow is an explicit cross-repository integration in the same item.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Missing decision or unprovable range refuses before enqueue and names the citation or missing premise. One exact row passes. | X1 |
| B2 | E2 | Existing row text survives exactly and additions pass. | X2 |
| B3 | E3 | Conflicted and overdue row PRs reach the existing findings inbox. | X3 |

## Dispatch prerequisites

- Held at dispatch true

## Open questions

Release the dispatch hold when the orchestrator identifies the authorized data checkout and its required-check entry point. Options are to supply that checkout and schedule the full outcome, or hold. Default hold. This clone cannot establish the private workflow path or its required-check registration.
