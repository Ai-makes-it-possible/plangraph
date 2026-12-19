# LE-CI-TRAIN-TREE-EVIDENCE

- plan_source. Keeper item `plangraph:LE-CI-TRAIN-TREE-EVIDENCE`, supplied spa-1090 item digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `57f05abfe584b3b8f1cc66581b203e693ceae3e3f2baf0932da3ecc95516496f`.
- tree SHA-256. `06751bfd06ef05ec8f62541c29f139617d7fb1918457eca7d8a81b3a77888b25`.
- evidence_after_deploy. After explicit gate authorization, record one authorized test-queue reword with the previous and replacement candidate IDs, matching tree, source run and attempt, current base, final protected verification and required gate result. Record full-run fallback for a changed tree.

## Objective

Verify reusable full CI evidence for a tree-identical reword of a current queue candidate while preserving exact candidate admission.

## Decision sources

- D-7133 rule 3.124 (D-7149 retirement) removes ordinary per-PR GO; D-7266/D-7267 put current changes through GitHub merge queue. Use `merge_group` candidate SHAs and the required queue `ci-gate`, while preserving the exact-head computed-GO contract where retained. The base queue deliberately requires a full fresh run (`docs/specs/CI-RUNS-ONCE-PER-TREE.md`, `.github/workflows/tests.yml:135–143` and `:1744–1759`). Existing `reuse-full` verifies a dispatched PR tree and never implies queue reuse (`rust/plangraph-cli/src/ci_select/dispatch.rs::scope` and `::verify`). D-6751 expressly prohibits skipping required jobs by its grant. Ship collection and protected verification in shadow with the current full-run rule. Activation of the reuse mode requires a specific owner ruling for `merge_group` reuse and scoped Gate-Edit authorization. Until both are recorded, leave the live workflow requiring full selection even if the shadow verifier proves a match.
- The source and replacement must be distinct forge-issued candidate commits in one protected repository, for the same ordered queue membership and comparison base. Require independently observed queue identity and association from the forge and Git objects, never a title, label, status description or proposed input alone. Compare the actual tested candidate tree with the replacement candidate tree. Require the same protected workflow, actions, policy and matrix inputs. Recheck the current main admission and queue/base relationship through the current protected gate. If authoritative membership for the old occurrence is unavailable (for example the queue ref was deleted), take the full route. No inference from a stale PR SHA, bare tree match or queue-branch naming.
- Use the latest eligible source run and its highest attempt with actual, full blocking suite execution, including the required gate and every required job of the applicable runner tier. Bind repo, source and current SHAs, base, queue occurrence, common tree, run, attempt and workflow pin. Reject newer pending/red attempts, incomplete job lists, missing required jobs, reused or text-only source runs and mismatched event or identity (`rust/plangraph-cli/src/land/go_verify.rs::ci` and `::full_jobs`, `rust/plangraph-cli/src/ci_select/dispatch.rs::verify_jobs`).

## State and ownership

The protected comparison-base binary owns the verification. The selection job owns a job-private versioned evidence record with source and destination coordinates and provenance. Pass only a run-scoped reference between the select job and gate. The final gate independently re-reads source run, attempt jobs and latest run metadata, verifies the candidate still matches, and recomputes equality from trusted Git objects. Existing approval, schema and replay policy use the replacement head. A vanished candidate, partial API response or changed source causes fresh selection when detected before skipping, and refusal of any reused rollup when detected at the final gate. A retried run owns a fresh verification. A source run that itself carried reuse evidence can never source another candidate.

## Call paths

Implement `land-train verify-queue-ci` under the comparison-base policy. The select job can call the command for telemetry and forward the typed provenance to the final queue verifier. Expose a separate `ci gate` path for an explicitly approved queue-proof mode, behind protected config owned by the comparison base and disabled by default. In proof mode only, the gate accepts verified source suite coverage while executing current candidate fast guards and main admission. Keep ordinary affected PR selection, PR dispatch reuse and legacy GO exact-head verification. A base revision missing the new command or policy always selects and judges full execution. On shadow rollout, the final step records valid/refused evidence and leaves the full gate result from the current workflow. No shadow status can satisfy the required check.

## Reuse

Extract the narrow trusted full-job and attempt verification from the existing Rust verifier so the queue and legacy paths share it with separate event and candidate binding. Use `go_verify::Pins`, `go_verify::full_jobs`, the attempt/job read pattern in `ci_select/dispatch.rs::verify` and the existing protected workflow base-binary pattern (`.github/workflows/tests.yml:64–77`, `:1744–1752`). Keep computed GO rows tied to `Evidence.head`; queue proof cannot populate a legacy GO approval.

## Tests

- `protected_queue_gate_accepts_reword_with_verified_old_attempt` drives Rust selection and final verification with a real tree-identical reword, exact source/current SHAs, the common tree and observed prior full attempt. Assert that the base workflow cannot carry this evidence through and shadow still runs full.
- `tree_reuse_rejects_changed_scope_or_latest_attempt` varies base, queue membership, workflow identity, checkout, missing or failed job, expired source and later pending or red attempt. A newer attempt between select and gate refuses proof. A reuse-derived run supplies no coverage.
- `unapproved_queue_reuse_cannot_satisfy_ci_gate` uses a forged workflow output and a valid proof in shadow, both with missing current suite jobs. Neither passes. The explicit-approval fixture accepts exactly verified coverage and still rejects a failing current mandatory guard.
- Keep the exact-head GO verifier regression as a control with the same Git objects. A checked-in workflow fixture must exercise its actual guarded verifier invocation rather than a bare success status.

## Non-goals

Ordinary current candidates still require the native merge queue. Review reuse, deploy rights, worktree state, automated rewords, reinterpretation of D-6751 and activation absent an owner ruling are outside the spec.

## Acceptance

Run the card command and require the workflow-to-verifier cases plus existing GO verifier controls. First land and read back shadow evidence. Record the owner ruling before changing protected activation state. Sequence after the class-based queue contract, native main-freeze gate, timing-pair change and flake reporting.

Planning estimate. 39,000 routing tokens.
