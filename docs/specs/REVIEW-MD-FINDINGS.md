# REVIEW-MD-FINDINGS

- plan_source. Operator item REVIEW.md per repo + finding schema (tier, class, file:line, trigger, consequence) + evidence gate + count-first seat summary SHA-256 2b54c580595013637185f1d80cea7982cbb2f53370d5ee0516634d5fb59cb1e7
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 825d5984a4152b38732c0be93f6c7ac81f80c139c0ffc0e374d13333badf3af5
- tree SHA-256. 7c1b245b70aef850657e1e229f4c29f417dbd90e31bf4599d36f0843a859c706
- evidence_after_deploy. Keep review_md_active off until OS-REVIEW-MD-V1 operator approval. For activation retain the reviewed guide digest, the gate receipt for two non-Claude seats and judge, and the exact prompt digest for the round.

## Objective

Make structured, evidenced review findings and a versioned repository review guide part of the review round contract.

## Decision sources

- The source title in the sb2 handoff of 2026-12-21 at 10.33 UTC is “REVIEW.md per repo + finding schema (tier, class, file:line, trigger, consequence) + evidence gate + count-first seat summary”. The header digest covers the UTF-8 title with its trailing newline. The supplied Why, How and Done govern the scope.
- Use the operator-answered plan-v2 excerpt in the brief. The named plan document is not present on main. Draft the at-most-80-line guide from confirmed finding history and `docs/REVIEW-METHOD.md`, with per-area failure examples, path exclusions, evidence requirements, nit limit and counts first. Keep activation an explicit boolean under the existing settings source. A merge of the draft cannot activate it.
- Require finding fields tier (`important`, `nit`, `pre-existing`), stable class, repository-relative file and line, trigger and consequence. Keep severity labels separate from tier. Bind evidence to the pinned review inputs and verify it by REVIEW-BLOCK-RULE. A pre-existing finding goes to the ledger and never to the fix queue. Give the fixer the whole evidenced class.
- `src/plangraph/review/tail.md:7` carries TEST-GAMING. Add TEST-DISCRIMINATION next to it, giving a plausible wrong implementation the added tests would reject, or a reason that no new test is needed. HIGH reviews ask for the threat model.

## State and ownership

- Read guide bytes once from the pinned repository revision when the flag is active. Give every seat over the same round and scope identical assembled body bytes. Carry seat metadata out of band. Preserve round prompt digest and at most one clarification receipt for missing file/line or trigger, then record LOW if still incomplete.
- Store parsed findings and counts on the authoritative round result before deriving its gate record. Later guide changes flow through RT-OVERSIGHT-IMPROVE-LOOP draft PRs, REVIEW-EVALSET and judge GO. Include guide changes in the operator's weekly summary through that loop.

## Call paths

- E1. The native whole-review prompt is `rust/pg-spawnd/src/native_writer_review.rs::review_prompt`; grouped scopes use `rust/pg-spawnd/src/review_part_scope.rs` and CLI review uses `rust/plangraph-cli/src/review.rs`. Assemble through the shared Rust guide contract and parse at the corresponding native and CLI verdict boundaries.
- Port the `src/plangraph/review/prompt.py::assemble` insertion position to the Rust assembly after the preamble. The frozen Python-only legacy path requires native cutover before claiming full path coverage. Coordinate shared finding ownership with REVIEW-BLOCK-RULE and the scoring inputs with REVIEW-EVALSET.

## Reuse

- Reuse `rust/worker-core/src/review_split.rs::unquoted_lines` and the round prompt and diff binding from `rust/pg-spawnd/src/native_review_verdict.rs::review_record_answer`. Use the existing family roster and gate receipt, extending their structured fields only as needed.

## Tests

- X1. E1, changed. cargo target review_findings_round::missing_trigger_or_location_is_reasked_once_then_low. Asserts B1's an invalid location or trigger re-ask exactly once and LOW when the finding remains incomplete
- X2. E1, changed. cargo target review_findings_round::pre_existing_finding_stays_advisory_with_summary_counts. Asserts B2's the reply starts with counts and pre-existing findings stay nonblocking
- X3. E1, changed. cargo target review_findings_round::guide_activation_and_high_prompt_bytes_are_round_scoped. Asserts B3's inactive guide exclusion, post-preamble insertion once approved, identical sibling prompt bytes, and HIGH threat model plus TEST-DISCRIMINATION
- X4. E1, changed. cargo target review_findings_round::guide_gate_requires_two_distinct_non_claude_seats_and_judge. Asserts B4's a gate receipt rejecting incomplete or invalid seat and judge coverage

## Non-goals

- Do not activate the guide by default or count the clarification as a fresh seat. Keep the separate evidence acceptance rules in REVIEW-BLOCK-RULE and Python frozen.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The fixture verifies an invalid location or trigger re-ask exactly once and LOW when the finding remains incomplete. | X1 |
| B2 | E1 | The fixture verifies the reply starts with counts and pre-existing findings stay nonblocking. | X2 |
| B3 | E1 | The fixture verifies inactive guide exclusion, post-preamble insertion once approved, identical sibling prompt bytes, and HIGH threat model plus TEST-DISCRIMINATION. | X3 |
| B4 | E1 | The fixture verifies a gate receipt rejecting incomplete or invalid seat and judge coverage. | X4 |

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test review_findings_round`

Update the affected entry-point documentation in `docs/REVIEW-METHOD.md`, `docs/SPAWNER.md` as required by the committed documentation map.

Map the new Rust sources and tests to the corresponding guide with the source-keyed fragments in the write set, using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`.

## Open questions

- What is the initial nit cap? Options are adopt a verified historical cap or ask OS-REVIEW-MD-V1 to approve one explicitly. Default to record it as an approval question in the guide draft. The Done text ends after the TEST-DISCRIMINATION alternative. Confirm whether any additional gate or reporting clause was omitted.
