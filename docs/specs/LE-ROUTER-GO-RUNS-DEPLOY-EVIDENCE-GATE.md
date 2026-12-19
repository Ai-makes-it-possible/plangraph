# LE-ROUTER-GO-RUNS-DEPLOY-EVIDENCE-GATE

- plan_source. Keeper item `plangraph:LE-ROUTER-GO-RUNS-DEPLOY-EVIDENCE-GATE`; D-7149 in `plangraph-data:router/docs/decisions-log.md:94`.
- base commit. c4fac016f53388403c4d5daf184d54ef59524558
- card SHA-256. ff3a67e253c501e002c1b3ca692d76487c1adf4a3a370ccb55912491f9b804d4
- tree SHA-256. 227af12c258b7394f0b2aa53997fa14ef047e0ec9b2752c546e965d3a724c08f
- evidence_after_deploy. Fixture output shows inactive-unit refusal and success with the exact valid dated exception; live record ties the report, gate decision and publication.

## Objective

Bind a deployment report and exception evaluation to the active GO decision before publication. The operator must identify the live gate to retain this item.

## Decision sources

- D-7149 removed `plangraph-data:router/bin/go-row-gate` before data base `33476bb8`. At the pinned Plangraph base `land/finish.rs::finish` publishes a GO row after a verified merge, and `land/go_verify.rs::verify` validates a different train evidence input. Applying a deployment refusal to the finish path would withhold a close record after merge and requires a separate authority decision.
- Prerequisite TRAIN-DEPLOYMENT-EVIDENCE-GO-ENFORCEMENT is visible on historical commit `5761fb36e` at `docs/deploy-evidence.md`. Its deploy-evidence report/gate and inventory setting are absent from the pinned main. That document is historical evidence, not a base interface. It describes a 24-hour pending-age threshold and dated exceptions of at most 14 days. Carry those thresholds only if the prerequisite lands with the same contract; use the landed gate's rules directly.
- DEFAULT retire the legacy router integration or fold the invariant into the present deployment policy after the prerequisite is merged. Alternatives are an approved pre-merge phase for blocking publication or an explicit post-merge policy specifying when GO recording and closure can be withheld.

## State and ownership

For a retargeted design, the gate must consume one report tied to the same project and operation attempt. The configured private host probe and exception data are data-repository inputs; the report and gate verbs own interpretation. Exit 1 prints blockers and withholds the gated effect. Exit 2 or report/read failure also refuses with its reason. The inventory setting `deploy_inventory_done` requires the Keeper owner and a read-back after enabling. A refused or dry-run path issues no GO write or Keeper setting mutation.

## Call paths

Locate the authorized GO owner first. Review `land/finish.rs::finish`, `land/finish_close.rs` and `land/go_verify.rs::verify` for the actual semantics. After the prerequisite, call the ordinary `plangraph deploy-evidence report --probe PROGRAM` and `gate --report FILE --exceptions FILE` before that owner's effect. Preserve result custody through resume without reusing stale reports. Use the data checkout only for operator-approved site config and exception inputs.

## Reuse

Use the merged report/gate implementation and fixtures when available. `land/deploy_evidence_tests.rs` covers a different landing-report boundary at this base. Do not duplicate exception date or host validation in the caller.

## Tests

Proposed `go_publication_requires_deploy_evidence` drives the replacement gate, with an inactive unit and a report bound to the same operation. Assert no publication, then success with a valid dated exception, and refusal for an expired exception, nonzero probe and malformed report. The requested commands and router door do not exist at the base.

## Non-goals

Reviving the historical router gate, adding independent exception logic, and weakening merge/close evidence are outside this item.

## Acceptance

Resolve the live gate question and prerequisite first. Confirm the native/data ownership and exact write inventory before dispatch.
