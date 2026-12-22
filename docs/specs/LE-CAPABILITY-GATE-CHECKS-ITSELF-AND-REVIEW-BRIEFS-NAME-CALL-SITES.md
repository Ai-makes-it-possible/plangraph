# LE-CAPABILITY-GATE-CHECKS-ITSELF-AND-REVIEW-BRIEFS-NAME-CALL-SITES

Exercise the capability checker on itself and require review evidence to trace callers

- plan_source. Supplied sb14-1102 item brief and the sb14f-1102 review order. Reviewed item specification SHA-256 aecaa4e3b97cf96d1a8239a9f84ecb1085711d8d4fdc264f94fb59c207717e7f.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. a7fb3eb2c963624934671f8b0e67013230b18766c92c69928404452c9a48d96a
- tree SHA-256. 898a9df50a33575c4e2dcb54735544bffbb6187f89b51df96dca94d55221da90
- spec format. typed-facts
- evidence_after_deploy. Retain the positive self-scan, seeded duplicate refusal, review evidence disposition and stock passing/failing commands for each activated ownership rule.

## Objective

Verify the ownership gate on its own crate and keep untraced findings and compile failures out of behavioral review evidence.

## Decision sources

`docs/specs/DUP-GATES.md` absorbs the self-check and call-site inventory design. Reuse it and make its landed checker an explicit prerequisite. This item owns review evidence enforcement, compile preflight and the self-test cases if they are still absent after DUP-GATES. The current receipt verifier lives in `rust/pg-spawnd/src/review_check_receipt.rs`. Verdict marker interpretation in `rust/worker-core/src/review_text.rs::completed_seat_verdict` is a separate responsibility.

## State and ownership

Bind each counted finding to the reviewed head, finding location and the closest traced production caller path/symbol or path/line. Resolve it against that head and the actual call chain before counting it. Give a report-level diagnostic for an unverified finding and preserve the existing weak/refusal semantics for its review. Compile the requested Rust test target under the same package/features/platform before collecting behavior. A compile refusal is diagnostic evidence only. Retain selected test ID, observed assertion failure and positive proof of execution for behavioral red. Use temp checkouts for positive/negative self-check inputs, discarding them on failure.

Generate one canonical docs-map fragment per source for `rust/pg-policy/tests/capability_self.rs`. Each maps to `docs/ci-gate.md`. The card glob authorizes the generated map filenames.

## Call paths

E1. Exercise the real pg-policy capability mode on its own crate and on a planted registered primitive duplicate via the DUP-GATES target. E2. Render and consume the finding field in the normal Rust review brief and receipt path, including ordinary and split seats. E3. Enforce the preflight at the existing native review check receipt boundary before a behavioral result is stored.

- E1. Stock capability gate.
- E2. Native review finding ingestion.
- E3. Behavioral red receipt.

## Reuse

Use the canonical capability ownership rules from DUP-GATES, the repository's positive execution receipts and the seat-output convention in `skills/review/references/seat-output.md`. Check `rust/pg-spawnd/src/native_review_verdict.rs::review_record_answer` for centralized native ingestion. Keep marker parsing in worker-core.

## Tests

- X1. E1, changed. cargo target capability_self::capability_gate_checks_its_own_crate. Asserts B1's result. File `rust/pg-policy/tests/capability_self.rs` (new). Test new. Invoke the landed capability gate against stock pg-policy and a planted duplicate in a fixture tree. Assert actual scanning and named refusal.
- X2. E2, changed. cargo target pg-spawnd::native_review_verdict::tests::untraced_review_finding_is_not_counted. Asserts B2's result. File `rust/pg-spawnd/src/native_review_verdict.rs` (changed). Test new. Drive native review ingestion with valid and missing/stale/unrelated caller fields. Keep the review from becoming PASS from dropping an untraced blocking finding.
- X3. E3, changed. cargo target pg-spawnd::review_check_receipt_tests::compile_failure_is_not_behavioral_red. Asserts B3's result. File `rust/pg-spawnd/src/review_check_receipt_tests.rs` (changed). Test new. Replay a real failed compile with no selected test execution and a compiled assertion failure. Only the latter contributes named red evidence.

## Non-goals

DUP-GATES retains ownership of activation and its gate inputs. Do not count a missing caller field as a lower-severity finding.

## Acceptance

Run the card commands after DUP-GATES is available. Record one stock pass and one planted failure per activated ownership rule and the separate compile/refusal and behavioral-failure evidence.

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The stock gate crate passes its rule and the planted duplicate is refused. | X1 |
| B2 | E2 | A counted finding has a real caller traced to the reviewed head. | X2 |
| B3 | E3 | Proof of compilation and actual test execution are required before recording behavioral red. | X3 |

## Questions

- What should a finding about a top-level entry point with no internal caller carry? Option A (default) would require its actual external invocation/registration and path. Option B would accept an explicitly enumerated entry-point field validated against the committed capability registry.
