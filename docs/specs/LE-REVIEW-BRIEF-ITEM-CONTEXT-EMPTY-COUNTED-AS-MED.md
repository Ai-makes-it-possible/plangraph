# LE-REVIEW-BRIEF-ITEM-CONTEXT-EMPTY-COUNTED-AS-MED

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-BRIEF-ITEM-CONTEXT-EMPTY-COUNTED-AS-MED, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections 5ae9c3b3617c0d0fd96592ce0602f9fe84acb274932613621225003e3ce7134f.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. ced6e088ecf445766312e39654da81dc0cc746d51a722040a9f0214f3215be9e
- tree SHA-256. d6d143dc9fd25353a5ae1cb6f03eb8aa3c39a92e7507c3267708ccb778987600
- evidence_after_deploy. Save one real seat prompt containing the ITEM CONTEXT block and its run record.

## Objective

Render exact-head item context on review launch and report findings about the review brief as process feedback.

## Decision sources

D-6839 governs blocking findings. At base, `src/plangraph/review/prompt.py::render_brief` substitutes an unavailable marker and `rust/pg-spawnd/src/native_writer_review.rs::brief_context` can omit fields. The Rust launch context must distinguish a computed empty set from missing evidence. The base template already names PROCESS.

## State and ownership

The Rust prepared request owns the canonical base and head and three typed values: derived symbols, callers and test evidence paths. Each value is either a verified list or an explicit computed empty result. A missing input, derivation failure, blank formatted value or unresolved slot in the Rust formatter refuses counted admission with `review_item_context_missing` and the field name. Rust never inspects the legacy renderer's placeholder value to decide whether context is available. Persist the authoritative rendered block with the exact prompt. Retain process findings with their original text and a separate count in the driver-facing outcome.

## Call paths

- E1. In `rust/pg-spawnd/src/launch.rs::request_for_launch`, bind local and registered review refs to immutable commits and invoke the Rust context builder before serializing the launch adapter request. Pass the result and a bounded ITEM CONTEXT block in the actual prompt sent to the adapter. Caller text is evidence, with reserved line markers escaped as data. A caller-supplied block is never the authoritative one. In the native writer, replace its legacy context rendering with the same typed builder and formatter. Derive added and changed public Rust items and top-level Python definitions, caller locations from the pinned head tree and changed test paths from the diff. Attach available exact-head test receipts separately. Preserve the block through tool-only stripping, inline review and part rendering at `rust/pg-spawnd/src/prompt.rs::prepare_launch`. Recompute for changed bound ranges and verify the final prepared bytes carry one block before harness launch or retry. For forwarding, the receiving owner runs the same seam from its pinned checkout. Writer and diagnostic prompts remain on their existing renderer.

- E2. Apply finding classification to outcome reporting and countable verdict validation. Match the normalized repository-relative primary finding path against the specific review brief and skill. A changed product file with the same basename at a different path remains a code finding. Criterion-blocking missing evidence keeps the negative verdict rule in the review skill.

## Reuse

Reuse `rust/pg-spawnd/src/native_writer_context.rs::changed_symbols` and `callers_line` through a crate-visible context builder. Use `rust/worker-core/src/review_run.rs::report` and `rust/worker-core/src/review_text.rs::classify_answer` for the shared parsed result. This replaces the counted-launch placeholder behavior. Coordinate the prompt ownership with the rubric and continuation specs.

Start after the seat-pool and item-key specs settle the shared launch boundary. Use a separate spawner-area documentation fragment to keep the parent page within its cap.

## Tests

- X1. E1, changed. cargo target review_item_context::admitted_review_renders_pinned_context_and_rejects_missing_fields. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_item_context.rs` (new). Use a two-commit fixture and a working tree at a different commit. Drive CLI and direct API counted launches from raw caller prompts, native writer prompt, and inline and retry dispatch. Assert the harness sees exactly one authoritative block with exact symbol, caller and test path evidence. Cover computed empty, caller-supplied headings or placeholder text, and field-level failures before dispatch.

- X2. E2, changed. cargo target review_item_context::review_brief_finding_counts_as_process_only. Asserts B2's observable outcome. File `rust/pg-spawnd/tests/review_item_context.rs` (new). Parse a brief-only MED as one PROCESS and zero blockers. Then add a MED at the fixture's changed product path components/review_brief.md, sharing the brief's basename. Assert one MED remains a code blocker while the original finding stays PROCESS.

## Non-goals

Writer rendering and diagnostic review keep their existing contract. The scope-fence spec owns NEW-REQ policy.

## Open questions

- Q1. How should confirmed empty categories render? A. Explicit computed-none value per field. B. Explicit item-authored applicability value verified against the diff. Default A.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The prompt contains all three computed fields and unresolved inputs fail with the field name. | X1 |
| B2 | E2 | A brief-only finding appears as one PROCESS with zero HIGH and MED. | X2 |
| I1 | E1 | The operator can inspect the recorded check against the deployed contract. | judged: deployment evidence / Save one real seat prompt containing the ITEM CONTEXT block and its run record. / Save the run or observed interval receipt with the item. |

Run the card's exact named checks and require each target to report one passing test per invocation. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry.

For each new source pattern, `docs-map.d/<fragment>.map` denotes the canonical path computed by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Expand this placeholder to real paths on the implementation card before dispatch. Map `rust/pg-spawnd/src/review_item_context.rs`, `rust/pg-spawnd/tests/review_item_context.rs` to `docs/SPAWNER.md` through this card's spawner-area fragment.

Use the scoped documentation fragments listed in the card. For any other mapped page already near or over its budget, replace the relevant prose in place within its verified budget. Keep shared documentation edits out of parallel implementation branches.
