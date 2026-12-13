# LE-CI-FLAKE-ENTRY-REPLAY

Outcome. Require replay evidence for changed tests to match the landing part and its applicable environments.

- plan_source. SPEC-CARD-PLAN draft 10, section 4 P1–P3, SHA-256 cae44c2a1179c397a4602789b70aadba05999ac71e396b7b0c4330cbcd100909.
- base commit. 22d34b76a8572b80eb19a4fc6c18327b78d7feda
- card SHA-256. f9c0bc684df4bd74d6be0abeb1203fa71b70f5faebd4012dc854f89cb689545f
- spec format. typed-facts
- tree SHA-256. 909be45b991d514aba8c9e0aacd3fd087080a794f18ef4bca41e6cd8ef47b3e0
- evidence_after_deploy. Live: On an authorized train, identify the actual readiness consumer and record the true part base, head, selected inventory and five applicable observations. Preserve the ordinary required CI result.

## Entry points

- E1. Existing tools/merge_batch_build.py::part_readiness_problems in the legacy train planner; confirm current production consumer before admission.
- E2. Existing tools/ci_select.py::entry_set and ::ready_problems, and the replay receipt generation owned by the admitted planner scope.
- E3. Existing rust/plangraph-cli/src/land/chain.rs::check_push; determine whether the active canonical train calls the predecessor readiness boundary. Outside draft writes.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A stacked child passes with a valid receipt measured against its own declared parent and refuses an otherwise valid wrong-base receipt. | X1 |
| I1 | E2 | Wrong environment or inventory refuses. Require five outcomes for applicable changed tests including rename and platform applicability. An empty changed-test set uses unchanged ordinary entry gates. | X2 |
| S1 | E2 | A one-in-five inconsistency records FLAKY and retains both streams without overwriting evidence for another environment or replay. | X3 |

## Verification

- X1. E1, changed. pytest tests/test_merge_batch_part_entry.py::test_stacked_readiness_uses_its_parent_receipt. Asserts B1's observable result.
- X2. E2, changed. pytest tests/test_ci_select_entry.py::test_replay_matches_platform_and_changed_inventory. Asserts I1's observable result.
- X3. E2, changed. pytest tests/test_ci_select_entry.py::test_inconsistent_replay_preserves_each_log. Asserts S1's observable result.

Anchors for new or changed fixtures are predicted until checked on the implementation head. Record the actual invoked nodes, results and exact-head receipt.

## Reuse and ownership

- R1. Serves B1, I1, S1. Reuse the current entry-set and changed-test selectors, declared parent, hosted-attempt binding and CI status. Keep parent-relative diff stable from refresh through consumption.

Bind replay evidence for changed tests to the actual landing part before relying on it in READY.

- Inputs and ownership. For a stacked child the actual comparison base is its declared parent head. For an independent part it is the effective protected base. Derive changed paths, test IDs and environment support from that comparison and current selectors. A receipt belongs to one base, head, environment and exact selected inventory; validate all four even for supplemental environments. Require five outcomes only for applicable changed tests. Implementation-only changes with an empty test inventory retain ordinary entry checks and do not require a replay receipt. A renamed edited test is discovered on the destination path. Environment/attempt log names never collide.
