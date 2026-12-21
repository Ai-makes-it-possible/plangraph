# CAP-DROP-HAND-EDIT-LINE-CEILING

- plan_source. Supplied item contract, 21 December at 12.33 UTC. SHA-256 of supplied title 2e0f2b7b5a9debe46a473056d4d25f82b3c1adc59269ee8a4c2d6ad28bfcea87
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. cd82c0b422400676a15291e5bc93bb1aebae23229fa7bf81863480ef697044d8
- tree SHA-256. 8ac5fb5e03bf88f588c4568f394ab6953193958e61428b0f2d34bc06aab6604d
- evidence_after_deploy. Attach the native gate results and production-entry parity proof when the protected-base cutover is authorized.

## Objective

Remove changed-line counting from Hand-Edit admission while preserving trailer and protected-path enforcement.

## Decision sources

D-6114 supersedes the old ceiling documented at `docs/ci-gate.md:315`. The active threshold is still `tools/ci_commit_gate.py:136`, reached via `tools/ci_commit_gate.py::check`. Preserve the path refusal in that function and the strict grammar in `tools/ci_commit_gate.py::message_violations`. D-7207 requires a Rust port or an already-migrated gate rather than a Python patch. The published attended rule at `skills/attended-implementer/SKILL.md:44` needs Q1's explicit disposition.

## State and ownership

The validator takes a pinned base and head, committed path changes and trailers from repository objects, and the existing trusted exception/evidence inputs. Maintain the existing read-only evaluation and exit results. A missing or unreadable path inventory must still fail where required to prove a commit did not touch a protected path. Line totals, binary numstat fields and count availability have no authority over Hand-Edit admissibility under D-6114.

## Call paths

Apply the rule at the production committed-range validator reached by CI and the installed hook checks. Preserve supported message-only mode. The base-pinned landing caller is `rust/plangraph-cli/src/land/cut_gate.rs` and currently extracts the base's Python gate. The current CI and landing consumers still execute the base Python gate at `.github/workflows/tests.yml:305` and `rust/plangraph-cli/src/land/cut_gate.rs:281`. The current hook uses it at `tools/hooks/pre-push:259`. This card is blocked until a separately authorized parity cutover places the native commit-trailer validator on main and proves CI, hook and base-pinned landing all use it. The card preflight requires the native module and Rust dispatch in the committed CI and landing call sites. Record the installed hook proof separately and rebase all predicted native paths and probes to the landed contract before dispatch.

- E1. Commit range Hand-Edit admission.
- E2. Commit range protected-path refusal.
- E3. Installed and message-mode policy parity.

## Reuse

Use the read-only gate and its existing regression suite as parity inputs. Use `rust/pg-policy/src/lib.rs::git` only for calls using its current-directory contract, and the public worker-core Git helpers for a fixture repository. Follow `docs/specs/DUP-GATES.md` for protected-base activation. Coordinate this migration with that lane before changing common inputs.

## Tests

- X1. E1, changed. cargo target commit_trailers::plain_hand_edit_has_no_diff_ceiling. Asserts B1's observable result. File rust/pg-policy/tests/commit_trailers.rs — new.
- X2. E2, changed. cargo target commit_trailers::hand_edit_still_refuses_protected_paths. Asserts B2's observable result. File rust/pg-policy/tests/commit_trailers.rs — new.
- X3. E3, changed. cargo target commit_trailers::installed_gate_preserves_range_and_message_policy. Asserts B3's observable result. File rust/pg-policy/tests/commit_trailers.rs — new.


## Non-goals

Keep file-size gates, protected auth and access paths, trailer grammar, authorization evidence and commit-message rule ownership in force.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Invoke the range gate on a valid Hand-Edit commit adding 200 lines on an ordinary path and a separate binary-file change. Both pass for the Hand-Edit rule. | X1 |
| B2 | E2 | Drive protected-path, malformed or absent trailer, and unavailable path inventory fixtures through the policy entry. Preserve the refusal and the normal Writer path. | X2 |
| B3 | E3 | Run message mode plus the installed protected range door against the same fixtures after Q2. Check authorized exceptions and working-tree independence. | X3 |

Run the former ceiling and protected-path cases through the effective native gate on the accepted base and implementation head. The public docs, attended skill and wording eval change in the same reviewed policy delta as the effective cap removal. Keep those edits blocked while any protected production door still enforces the Python limit. Require the authorized Gate-Edit ruling and installed-hook parity evidence.

Run the card check. Test rows X1, X2, X3 appear in the card command and tree.

The docs-map row denotes the content-derived mapping file. Resolve its canonical path from the new source rule and freeze the exact path in the dispatch card when the source grouping is settled.

## Questions

- Q1. Does the later attended skill text intentionally retain a delegation-size threshold? Default: remove the numeric Hand-Edit ceiling everywhere D-6114 applies and keep the qualitative small-edit delegation guidance. Option B: retain advisory guidance with an owner ruling distinguishing it from an admission ceiling.
- Q2. Which protected gate migration owns activation? Default: use a separately authorized commit-gate port/cutover first, then rebase and reduce this write set to the actual native validator and affected docs. Option B: authorize a different protected native entry in the prerequisite. Update the card scope and probes to match that landed entry before starting this change.
