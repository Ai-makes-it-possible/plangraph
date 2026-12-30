# LE-CI-GO-VERIFY-REUSED-RUN-BINDING

- plan_source. Supplied item plangraph:LE-CI-GO-VERIFY-REUSED-RUN-BINDING, priority 8, review tier high. SHA-256 13dd7732aee77336f3d2ce450d930181c75132a2601c98d812c68f93f3799e3e of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. 443ddc02771740f8387ebd3430403f09b7f925f40c416bdb4b5ab62b69a4b8b6
- tree SHA-256. 4963ab55bee98829ed34edd609ddac4fa86c3615fc1c2324407b4b65444a1b60
- evidence_after_deploy. After authorized merge, retain the green full run and a tree-identical reword’s reuse receipt and GO row with both heads. The spec correction uses offline evidence only.

## Objective

Computed GO accepts a full CI run only through a verified same-tree reword binding and names both heads in the GO row.

## Decision sources

`ci_select/dispatch.rs::scope` already verifies the exact merge, protected policy and source attempt. `land/go_verify.rs::ci` requires an exact head and tests the full matrix. `land/go_collect.rs::collect_ci` binds the attempt to its observed head. The supplied contract requires an explicit producer record for both heads.

Fetched main 43b11372 adds CI input selection paths and changes PostgreSQL workflow fixture selection. The observed production producer is Rust `plangraph ci reuse-full`; the historical Python fallback in tests.yml is frozen and supplies no new two-head authority.

## State and ownership

Version the protected producer receipt as `{"version":1,"repository_id":12,"repo":"owner/repo","pr":34,"base":"<commit>","source_head":"<A>","target_head":"<B>","target_merge":"<merge>","tree":"<tree>","workflow_blob":"<blob>","source_run_id":56,"source_attempt":1,"target_run_id":78,"target_attempt":1,"full":true}`. IDs and attempts are positive integers; Git objects are full lowercase IDs. Serialize only after both heads resolve, both descend from the pinned base, B’s checkout merge has parents [base,B], and merge(B), A and B share a tree. Verify workflow identity across base, A, B, B merge and trusted workflow SHA; retain pinned policy-path comparison and matrix for both ranges. Check the source’s latest trusted successful attempt against A and its original required jobs, and target receipt provenance against B’s exact PR, run, attempt, workflow and repository. Incomplete, untrusted, stale or mismatched data gives `ci_unbound`; never infer reuse from tree equality or a PR-provided JSON file.

## Call paths

Extend `reuse-full` with `--source-head` for proof-only mode and required target PR/attempt coordinates. Proof mode writes exactly one receipt JSON to stdout, bypassing `test_loss::report` and `write_selection`; ordinary workflow selection retains both and materializes the verified receipt in the existing protected reuse path. Wire protected workflow production and receipt retrieval into go_collect with bounded exact-run metadata and trusted artifact checks. Populate typed evidence distinct from `Ci.head`; `go_verify` and its CLI independently bind the protected producer and recheck the pinned coordinates before honoring it, while retaining identical-head behavior, migration and operator gates, job/attempt validation and branch pins. Extend computed row format/parser in `go_publish.rs` and the GO rendering in `finish_row.rs` to name source CI head and requested head, with legacy exact-head rows still readable.

- E1. Rust protected select/dispatch proof and workflow receipt.
- E2. GO collection, verification and stored round-trip row.

## Reuse

Share `dispatch::scope`, source run and job provenance checks, and existing `gate.rs` reuse wiring. No candidate-owned producer. Retain full matrix, latest attempt, publisher and repo fences.

## Tests

- X1. E1, changed. cargo target plangraph_cli::ci_select::dispatch::tests::ci_select_dispatch_proof_binds_to_the_exact_green_attempt. Asserts B1's observable result. Combine the real Git graph in dispatch_tests.rs scope fixture with its attempt API fixture. Cover full same-tree source, moved merge, base ancestry, workflow blob mismatch, and no output side effects in proof-only mode.
- X2. E2, changed. cargo target plangraph_cli::land::go_verify_tests::the_workflow_event_and_binding_are_pinned. Asserts B2's observable result. Drive collector and verifier fixtures and test GO row readback. Full valid reuse passes with both heads. Wrong tree, non-full, stale attempts, other PR/repo and a fabricated receipt all fail.

Use the card command in the implementation checkout. Record the selected test count, red on the base, and green on the implementation. Offline fixtures use synthetic inputs.

## Non-goals

No authority for subset runs or for unverified historical fallback records.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A trusted exact full source attempt yields a receipt for the tree-identical target only. | X1 |
| B2 | E2 | GO binds the same-tree reword and names both heads. Tree-different or non-full reuse stays ci_unbound. | X2 |

## Dispatch prerequisites

- Held at dispatch false

## Open questions

Gate-Edit is an exact-head landing prerequisite through the existing operator-class gate for go_verify and any workflow path. Request and record it before landing; this packet grants nothing. Pin the protected receipt upload/download mechanism in implementation and exercise its provenance before accepting any reuse.
