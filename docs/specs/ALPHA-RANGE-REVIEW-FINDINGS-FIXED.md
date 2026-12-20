# ALPHA-RANGE-REVIEW-FINDINGS-FIXED

- plan_source: Supplied Keeper digest for `plangraph:ALPHA-RANGE-REVIEW-FINDINGS-FIXED`; D-7271, D-7266 and D-7267; pinned range 1eaad4bb1..a1a33f640 in the Keeper digest.
- base commit: `e75569ca387213a86155c6c1a8727b4f225d4b9a`
- card SHA-256: 6622ed9dcc9ec30dd25a184dfe9edd6258edb589b880dd7ffef9147a99126b68
- tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
- evidence_after_deploy: Attach the complete archived finding-to-disposition rows and each landed tranche SHA or verified successor PR head with its applicable delta review. Keep the original archive unchanged.

## Objective

Reconcile all archived HIGH and MED findings for the pinned alpha range to verified fixes or authorized dispositions on their main-targeted tranches.

## Decision sources

The supplied Keeper digest pins the source to the attended kit's `alpha-open-findings.txt`, copied from the Keeper data directory's `evidence/alpha-seats-20261217/` archive. It reports 33 HIGH/MED lines and 21 LOW lines across 21 of 67 parts for `1eaad4bb1..a1a33f640`. D-7271 binds PR 1457 to its main merge `1b339e3f1`. Main also contains `f23e983a` (oversight tranche) and the PR 1483 merge `342e808ed` (including the Keeper-listed T9 fixes). These commits are candidates for specific matching findings. D-7266 splits PR 1449 into the tranche ledger. D-7267 halts writes to alpha and beta and requires review of the delta from the reviewed head.

Review r1 muse: rejected, `src/plangraph/planner/card.py::_path_problem` restricts card inputs to repository-relative paths, and the cited finding archive belongs to the private attended kit. The relative source locator and counts above come from the Keeper digest. The attended owner must attest the SHA-256 of the actual export before the card can pass.

## State and ownership

The attended owner retains the archive and D-7266 ledger. Before verification export the archived rows to `ALPHA_FINDING_SOURCE`, a TSV with header `source_id severity part_head` using tabs. The source ID is the archive-relative review filename and original line number. Preserve all 54 source lines, including aliases across seats, and supply the owner's attested digest as `ALPHA_FINDING_SOURCE_SHA256`. Maintain a second TSV at `ALPHA_FINDING_INVENTORY` with header `source_id severity part_head tranche_key owner tranche_head disposition evidence` using tabs. Every HIGH/MED row retains its source ID and original part head. `tranche_key` is the Keeper item, `owner` the current claim holder or responsible principal, and `tranche_head` the bound full head. A `fixed` row cites its exact main-ancestor fix and test/review receipt. A `rejected` row cites the authorized decision. An `open` row retains its bound owner and repair card and fails closure.

## Call paths

For each row consult the original reviewed scope and the tranche ledger. Verify the cited fix reaches main in the matching tranche and has applicable evidence. Before dispatch, fill the tranche Keeper key, owner and full reviewed/repair head for each open row from that ledger and file a child repair card for each independently landable write scope, with a dependency from this parent. A child includes original finding IDs, source head, exact write paths and a failing named Rust regression. Keep unresolved ownership or head binding out of dispatch. Retained passes apply to unchanged reviewed blobs. Re-review the changed scope with the relevant protected tier.

## Reuse

Use D-7266's tranche evidence and the review protocol in the attended operating model. The old combined-range spec is historical scope evidence for the pinned range, and the PR 1449 reference remains available. Keep existing Rust regression results under their tranche's evidence. This parent authorizes zero implementation writes until a real outstanding finding has an identified owner and exact write scope.

## Tests

The card checks the three known landing anchors, the source digest, the archived counts, and exact membership and disposition of the 33 HIGH/MED rows. Missing source or attestation fails on the base. A missing, duplicate, extra, open or unowned row fails even when all three anchors are green. Verify each cited proof against its tranche before signing the inventory.

## Open evidence for implementation

The attended owner must supply the source export and attestation and bind each outstanding row to a repair card and owning tranche. The source archive and actual row-to-tranche assignments were unavailable in this checkout.

## Non-goals

The existing tranche and tier rules govern review coverage and repair scope. PR 1449 remains the reference for the legacy alpha range.

## Acceptance

Pass the anchor check and account for all 33 HIGH/MED lines without an unresolved disposition. LOW findings remain tracked where already assigned. Keep D-7266's PR 1449 reference open through the final tranche. No alpha or beta update is required.
