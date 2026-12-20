# LE-CI-TRAIN-TREE-EVIDENCE

- plan_source. Keeper item `plangraph:LE-CI-TRAIN-TREE-EVIDENCE`, supplied spa-1090 item digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `8c6ebebb1d583175ca5c4bf357dd89724a3918112eb082e460489f9ba3e3dd9e`.
- tree SHA-256. `92c4619049832c3835dcb349dfcd5290f941688644d1f48534d290964edef221`.
- evidence_after_deploy. After explicit gate authorization, record one authorized test-queue reword with the previous and replacement candidate IDs, matching tree, source run and attempt, current base, final protected verification and required gate result. Record full-run fallback for a changed tree.

## Objective

Verify reusable full CI evidence for a tree-identical reword of a current queue candidate while preserving exact candidate admission.

## Decision sources

- D-7133 rule 3.124 (D-7149 retirement) removes ordinary per-PR GO; D-7266/D-7267 put current changes through GitHub merge queue. Use `merge_group` candidate SHAs and the required queue `ci-gate`, while preserving the exact-head computed-GO contract where retained. The base queue deliberately requires a full fresh run (`docs/specs/CI-RUNS-ONCE-PER-TREE.md`, `.github/workflows/tests.yml:135–143` and `:1744–1759`). Existing `reuse-full` verifies a dispatched PR tree and never implies queue reuse (`rust/plangraph-cli/src/ci_select/dispatch.rs::scope` and `::verify`). D-6751 expressly prohibits skipping required jobs by its grant. Ship collection and protected verification in shadow with the current full-run rule. Activation of the reuse mode requires a specific owner ruling for `merge_group` reuse and scoped Gate-Edit authorization. Until both are recorded, leave the live workflow requiring full selection even if the shadow verifier proves a match.
- The activation file is `.github/workflows/queue-ci-policy.toml`. Ship `[tree_reuse]` with `enabled = false` and `decision = ""`. Activation requires a later gate-authorized commit setting `enabled = true` and `decision = "D-NNNN"` to the recorded owner ruling. Read this file with `git show BASE:.github/workflows/queue-ci-policy.toml` where `BASE` is `merge_group.base_sha` from the forge event, checked against the candidate Git graph. No workflow output, checkout-relative file or environment override can activate reuse. Absent or invalid config, false, or an invalid/missing decision selects full and cannot accept a reused rollup. The new policy file is under the existing Gate-Edit glob in `tools/ci_commit_gate.py::GATE_PATHS`.
- The source and replacement must be distinct forge-issued candidate commits in one protected repository, for the same comparison base and ordered PR membership. Read each attempt via `GET /repos/OWNER/REPO/actions/runs/RUN/attempts/ATTEMPT`. Bind `id`, `run_attempt`, `check_suite_id`, `head_sha`, `event`, `workflow_id` and `repository.id`. Use each run's `pull_requests[]` entries with `number`, `head.sha`, `head.repo.id`, `base.ref` and `base.repo.id`. Walk each candidate's two-parent first-parent chain back to the bound comparison base. Each second parent must match one and only one of that run's PR heads, with the matched PR numbers in the reverse walk order. Require the same ordered PR numbers and repo binding across both candidates. Match the current candidate's members to a single contiguous ordered slice of the live queue and require the same current PR heads.

  Query the live queue through GitHub GraphQL using this selection. Pass the trusted repository and default-branch name as variables.

  ```graphql
  query QueueMembers($owner: String!, $repo: String!, $branch: String!) {
    repository(owner: $owner, name: $repo) {
      databaseId
      mergeQueue(branch: $branch) {
        entries(first: 100) {
          pageInfo { hasNextPage }
          nodes {
            id
            position
            pullRequest { number headRefOid baseRefName repository { databaseId } }
          }
        }
      }
    }
  }
  ```

  Read the live queue again at the gate and require the same current entry IDs and ordered members observed at selection. Require complete unambiguous forge rows, unique positions, accessible Git objects and proof of the exact comparison base. If the historical run lacks PR associations, the live queue is unavailable or incomplete, or the candidate lacks the required two-parent shape, select full. Use the run and attempt to identify the historical occurrence. The live response does not reconstruct historical membership. Compare both candidate trees and protected workflow, actions, policy and matrix inputs, and retain current main admission. [GitHub merge queue fields](https://docs.github.com/en/graphql/reference/pulls), [repository query](https://docs.github.com/en/graphql/reference/repos), and [workflow runs](https://docs.github.com/en/rest/actions/workflow-runs).
- Use the latest eligible source run and its highest attempt with actual, full blocking suite execution, including the required gate and every required job of the applicable runner tier. Bind repo, source and current SHAs, base, queue occurrence, common tree, run, attempt and workflow pin. Reject newer pending/red attempts, incomplete job lists, missing required jobs, reused or text-only source runs and mismatched event or identity (`rust/plangraph-cli/src/land/go_verify.rs::ci` and `::full_jobs`, `rust/plangraph-cli/src/ci_select/dispatch.rs::verify_jobs`).

## State and ownership

The protected comparison-base binary owns verification. The select job exposes a string output `queue-ci-proof` containing the artifact name `queue-ci-proof-RUN-ATTEMPT` for the current workflow run and attempt. Upload one file `proof.json` under that name. The strict version 1 JSON object contains `version`, `repo_id`, `base_sha`, `tree_sha`, `workflow_blob`, `source` and `candidate` objects each with `head_sha`, `run_id`, `attempt`, and `check_suite_id`, and an ordered `members` array with `pr`, `entry_id`, `source_pr_head` and `candidate_pr_head` fields. Reject unknown or duplicate fields, malformed object IDs, empty membership or nonpositive numeric IDs. Use the same schema for informational shadow artifacts. Read the artifact only from the current workflow run, with the attempt in its expected name. Treat its fields solely as claims. Independently re-read the source run/attempt and latest run metadata, verify exact attempt jobs and live queue membership, and recompute equality from Git objects. Existing approval, schema and replay policy use the replacement head. A reused source run can never source another candidate.

## Call paths

Implement `land-train verify-queue-ci` under the comparison-base policy to compute the selection proof or a full-run reason. Wire `plangraph ci gate --queue-ci-proof FILE --queue-ci-event FILE` to the required final job. Use `GITHUB_EVENT_PATH` for the event file and the current run ID/attempt from the Actions context to check that the carrier names this candidate. Expose a distinct `queue-ci-mode` select output with `full`, `shadow` or `reuse`. For `full` or `shadow`, require full current coverage. Shadow can print a proof diagnostic and uses no artifact to satisfy a job. Emit `reuse` only with enabled base policy and completed select-side verification. In that mode a missing output, missing/duplicate/wrong-attempt artifact, bad schema or any final mismatch fails the required job. A failure before select chooses reuse takes the full route. In proof mode still execute current candidate fast guards and main admission. Keep affected PR selection, PR dispatch reuse and legacy GO exact-head checks. A base revision missing the verifier or policy has only the full-coverage path.

## Reuse

Extract the narrow trusted full-job and attempt verification from the existing Rust verifier so the queue and legacy paths share it with separate event and candidate binding. Use `go_verify::Pins`, `go_verify::full_jobs`, the attempt/job read pattern in `ci_select/dispatch.rs::verify` and the existing protected workflow base-binary pattern (`.github/workflows/tests.yml:64–77`, `:1744–1752`). Keep computed GO rows tied to `Evidence.head`; queue proof cannot populate a legacy GO approval.

## Tests

- `protected_queue_gate_accepts_reword_with_verified_old_attempt` drives Rust selection and final verification with a real tree-identical reword, exact source/current SHAs, the common tree and observed prior full attempt. Assert that the base workflow cannot carry this evidence through and shadow still runs full.
- `tree_reuse_rejects_changed_scope_or_latest_attempt` varies base, ordered queue rows, empty run PR associations, incomplete GraphQL results, workflow identity, checkout, missing or failed job, expired source and later pending or red attempt. A newer attempt or changed live entry IDs between select and gate refuses proof. A reused run supplies no coverage.
- `unapproved_queue_reuse_cannot_satisfy_ci_gate` uses a candidate-only activation file, missing/invalid base config, a forged output and a valid shadow proof with missing current jobs. Each refuses reuse. The explicit-approval fixture accepts exactly verified coverage. Removing or replacing the artifact after select chooses reuse fails the gate, as does a failing current mandatory guard.
- Keep the exact-head GO verifier regression as a control with the same Git objects. A checked-in workflow fixture must exercise its actual guarded verifier invocation rather than a bare success status.

## Non-goals

Ordinary current candidates still require the native merge queue. Review reuse, deploy rights, worktree state, automated rewords, reinterpretation of D-6751 and activation absent an owner ruling are outside the spec.

## Acceptance

Run the card command and require the workflow-to-verifier cases plus existing GO verifier controls. First land and read back shadow evidence from GitHub. Actual availability of complete historical PR associations in merge-group run responses is a live prerequisite for activation. Record a full-route reason and leave activation disabled when the forge omits them. Record the owner ruling before changing protected activation state. Sequence after the class-based queue contract, native main-freeze gate, timing-pair change and flake reporting.

Planning estimate. 39,000 routing tokens.
