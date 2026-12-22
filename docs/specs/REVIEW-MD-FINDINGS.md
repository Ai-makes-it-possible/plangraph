# REVIEW-MD-FINDINGS

- plan_source. Operator item REVIEW.md per repo + finding schema (tier, class, file:line, trigger, consequence) + evidence gate + count-first seat summary SHA-256 2b54c580595013637185f1d80cea7982cbb2f53370d5ee0516634d5fb59cb1e7
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. cf64a1c10931e3dd994a4c7e29e7b3a86b14e0c2747c0acb5a6f3008b78f2b38
- tree SHA-256. 76c20069744807355291a6792cd101220d93a79d04469df736124fb495c4bb93
- evidence_after_deploy. Keep review_md_active off until OS-REVIEW-MD-V1 operator approval. For activation retain the reviewed guide digest, the gate receipt for two non-Claude seats and judge, and the exact prompt digest for the round.

## Objective

Make structured, evidenced review findings and a versioned repository review guide part of the review round contract.

## Decision sources

- The source title in the sb2 handoff of 2026-12-21 at 10.33 UTC is “REVIEW.md per repo + finding schema (tier, class, file:line, trigger, consequence) + evidence gate + count-first seat summary”. The header digest covers the UTF-8 title with its trailing newline. The supplied Why, How and Done govern the scope.
- Use the operator-answered plan-v2 excerpt in the brief. The named plan document is absent from the pinned base. Draft the at-most-80-line guide from confirmed finding history and `docs/REVIEW-METHOD.md`, with per-area failure examples, path exclusions, evidence requirements, a nit limit and counts first. Define `[review].review_md_active` in the typed schema in `rust/plangraph-cli/src/site/config.rs::SiteConfig` and `examples/site.toml.example`. Default to false. Add a shared Rust settings type and reuse the site path resolution from `rust/worker-core/src/lab_profile.rs::Lab::load` for the daemon. Preserve strict parsing of unknown configuration keys. A merge of the draft does not activate it.
- Require finding fields tier (`important`, `nit`, `pre-existing`), stable class, repository-relative file and line, trigger and consequence. Keep severity labels separate from tier. Bind evidence to the pinned review inputs and verify it by REVIEW-BLOCK-RULE. A pre-existing finding goes to the ledger and never to the fix queue. Give the fixer the whole evidenced class.
- `src/plangraph/review/tail.md:7` carries TEST-GAMING. Add TEST-DISCRIMINATION next to it, giving a plausible wrong implementation the added tests would reject, or a reason that no new test is needed. HIGH reviews ask for the threat model.

## State and ownership

- Read guide bytes once from the pinned repository revision when the flag is active. Give every seat over the same round and scope identical assembled body bytes. Carry seat metadata out of band. Preserve round prompt digest and at most one clarification receipt for missing file/line or trigger, then record LOW if still incomplete.
- Store parsed findings and counts on the authoritative round result before deriving its gate record. Later guide changes flow through RT-OVERSIGHT-IMPROVE-LOOP draft PRs, REVIEW-EVALSET and judge GO. Include guide changes in the operator's weekly summary through that loop.

## Call paths

- E1. The native whole-review prompt is built by `rust/pg-spawnd/src/native_writer_review.rs::review_prompt`. Grouped scopes use `rust/pg-spawnd/src/review_part_scope.rs` and the CLI uses `rust/plangraph-cli/src/review.rs`. Parse CLI seat text in `rust/plangraph-cli/src/review_outcome.rs::evaluate_seat_record`; the dispatch caller consumes its structured result. Resolve seat-independent bytes before launches.
- E2. `SiteConfig::parse` reads the explicit opt-in and the shared Rust site loader supplies the same value to the daemon. Keep absent settings off and require the approved digest when the flag is enabled.
- Port `src/plangraph/review/prompt.py::assemble`'s post-preamble insertion to Rust. Full path coverage needs native cutover of the legacy Python-only launch. Coordinate shared finding ownership with REVIEW-BLOCK-RULE and scoring inputs with REVIEW-EVALSET.

## Reuse

- Reuse `rust/worker-core/src/review_split.rs::unquoted_lines` and the reviewed-head, changed-path, entry-point and guard checks in `rust/pg-spawnd/src/native_review_verdict.rs::review_record_answer`. Establish the round prompt digest in the shared renderer and persist it with the bound round before dispatch. `rust/pg-spawnd/src/cli_review_binding.rs::binding` provides diff identity on the existing CLI harness path. Preserve that binding where present and keep it distinct from the new round prompt identity. Reuse the family roster and gate receipt.

## Tests

- X1. E1, changed. cargo target review_findings_round::missing_trigger_or_location_is_reasked_once_then_low. Asserts B1's an invalid location or trigger re-ask exactly once and LOW when the finding remains incomplete. Test file `rust/pg-spawnd/tests/review_findings_round.rs` (new).
- X2. E1, changed. cargo target review_findings_round::pre_existing_finding_stays_advisory_with_summary_counts. Asserts B2's the reply starts with counts and pre-existing findings stay nonblocking. Test file `rust/pg-spawnd/tests/review_findings_round.rs` (new).
- X3. E1, changed. cargo target review_findings_round::guide_activation_and_high_prompt_bytes_are_round_scoped. Asserts B3's inactive guide exclusion, post-preamble insertion once approved, identical sibling prompt bytes, and HIGH threat model plus TEST-DISCRIMINATION. Test file `rust/pg-spawnd/tests/review_findings_round.rs` (new).
- X4. E1, changed. cargo target review_findings_round::guide_gate_requires_two_distinct_non_claude_seats_and_judge. Asserts B4's a gate receipt rejecting incomplete or invalid seat and judge coverage. Test file `rust/pg-spawnd/tests/review_findings_round.rs` (new).
- X5. E2, changed. cargo target site_config::review_md_active_is_opt_in. Asserts B5's real typed parser accepts explicit false and true, defaults to off, and rejects unknown keys and bad types. Test file `rust/plangraph-cli/tests/site_config.rs` (changed).
- X6. E1, changed. cargo target review_findings_cli::cli_uses_structured_seat_findings. Asserts B6's real CLI seat response reports counts and keeps pre-existing findings advisory. Test file `rust/plangraph-cli/tests/review_findings_cli.rs` (new).

## Non-goals

- Do not activate the guide by default or count the clarification as a fresh seat. Keep the separate evidence acceptance rules in REVIEW-BLOCK-RULE and Python frozen.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The fixture verifies an invalid location or trigger re-ask exactly once and LOW when the finding remains incomplete. | X1 |
| B2 | E1 | The fixture verifies the reply starts with counts and pre-existing findings stay nonblocking. | X2 |
| B3 | E1 | The fixture verifies inactive guide exclusion, post-preamble insertion once approved, identical sibling prompt bytes, and HIGH threat model plus TEST-DISCRIMINATION. | X3 |
| B4 | E1 | The gate receipt rejects incomplete or invalid seat and judge coverage. | X4 |
| B5 | E2 | The site parser recognizes the typed flag, defaults to off and retains strict validation. | X5 |
| B6 | E1 | The CLI path applies the shared structured findings contract to real fixture seat output. | X6 |

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test review_findings_round && cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test site_config review_md_active_is_opt_in && cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test review_findings_cli`

Update `docs/REVIEW-METHOD.md`, `docs/SPAWNER.md`, `docs/site-config.md`, `docs/spawner-seats.md` for the affected entry points and committed documentation map.

Before dispatch, expand `docs-map.d/<fragment>.map` in the implementation card and tree to one exact source-keyed row per new Rust file without a matching committed rule. Derive each path with the public `rust/worker-core/src/writer_docs_map.rs::fragment_path` export and map the source to its write-set guide.

## Open questions

- What is the initial nit cap? Options are adopt a verified historical cap or ask OS-REVIEW-MD-V1 to approve one explicitly. Default to record it as an approval question in the guide draft. The Done text ends after the TEST-DISCRIMINATION alternative. Confirm whether any additional gate or reporting clause was omitted.
