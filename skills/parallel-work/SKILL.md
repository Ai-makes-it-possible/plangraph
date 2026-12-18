---
name: parallel-work
description: Coordinate independent writers, worktrees, and reviewed integration. Use when assigning simultaneous changes, combining worker branches, or preparing the pull request that carries shared checks.
---

# Parallel work

- Establish one accountable writer per change, with a recorded base, scope, acceptance
  checks, and dependencies. Require disjoint write sets, including shared tests,
  fixtures, and generated files. When scopes overlap, assign the shared file to one writer
  and make its consumers depend on that change, or give the combined change one owner.
- Give each writer a separate worktree and branch from the intended integration base.
  Record the base and resulting head. A resumed writer keeps its work and findings.
  After an interrupted launch, reconcile the run record before trying another launch.
- Keep writer commits independently reviewable. Have writers reproduce named failures
  first, then run the affected checks. Review the base-to-head change with an independent
  reviewer and identify the exact head in the verdict. After fixes, check the delta
  and resolve each earlier finding before accepting the new head.
- Have the authorized integrator fold accepted changes in dependency order.
  Resolve overlaps with the owning writer and preserve unaffected changes.
  Use one pull request for the resulting integration candidate and attach its
  review and CI records. Require evidence for the exact integration head.
  If a conflict resolution or retarget changes that head, repeat the checks
  that cover the new candidate before landing.
- If a combined run fails, identify the owning change from the failing tests and
  the candidate diff. Return the named failures to its writer and rebuild the
  candidate from the remaining eligible changes when the branch policy allows it.
- For one independent small change, use the project's single-change workflow.

## Project fit

Set writer and worktree ownership, permitted branch operations, base and integration
branches, batch limits, review gates, who may publish and merge, and the affected and
full CI commands. Record where launch receipts, reviewed heads, and CI results live.

<!-- end general skill -->

### Plangraph

Use [batch writer](../batch-writer/SKILL.md) for a writer batch,
[phase batch orchestration](../phase-batch-orchestration/SKILL.md) for phase
checkpoints, and the attended implementer's [integration and landing
rules](../attended-implementer/references/operating-model.md#integration-and-landing)
when preparing a pull request or admitting it to the merge queue.
