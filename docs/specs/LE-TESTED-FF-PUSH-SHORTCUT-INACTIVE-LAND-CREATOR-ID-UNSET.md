# LE-TESTED-FF-PUSH-SHORTCUT-INACTIVE-LAND-CREATOR-ID-UNSET

- plan_source: Supplied Keeper digest for `plangraph:LE-TESTED-FF-PUSH-SHORTCUT-INACTIVE-LAND-CREATOR-ID-UNSET`; rule 3.100(6), D-6969, D-7162 and D-7267; landed oversight code f23e983a.
- base commit: `e75569ca387213a86155c6c1a8727b4f225d4b9a`
- card SHA-256: 4d3ca71c5cd6828723ab8ef71d3d0406a11459c2135321d9f718db4c885c4356
- tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
- evidence_after_deploy: For an authorized tested-ff push, save its SHA, CI run and attempt and tested=true output. If production uses only the GitHub queue, attach a production merge-group run and record that the land-App configuration request has no active caller.

## Objective

Verify exact-evidence tested-ff selection for any remaining authorized land-App push and close the historical configuration finding with current landing evidence.

## Decision sources

The 67 duplicate runs and unset variables describe the November sample in the digest. `.github/workflows/tests.yml:129` only supplies land-App evidence on pushes with `LAND_CREATOR_ID` set. `ci_select/evidence.rs::landing` requires the trusted numeric creator, latest successful authorization and CI statuses, matching run and attempt, and the same tree. Rule 3.100(6) authorizes reuse after full CI. D-7162 is a same-workflow and same-head PR reuse decision, not authority to trust an arbitrary merge-group result. D-7267 made merge groups the default and `tests.yml:135` keeps them full. Main commit `f23e983a` (PR 1474) already added the oversight check for all three variables.

## State and ownership

The repository variable belongs to the repository owner or authorized delegate. Read the actual mode and variable presence first. If an authorized legacy tested-ff path remains in use and the variable is absent, the owner derives the numeric bot user ID of the App that posts `land-auth`, sets the variable and reads it back. Do not enable self-hosted execution as part of this verification. Oversight reports presence for all three variables without supplying their values.

## Call paths

Verify `plangraph ci select` through `tests.yml` on a real authorized push to main and read the selection output and required job result. The queue-owned path supplies full CI for the merge group. If queue is the sole landing mode, record the historical tested-ff request as superseded and cite the queue candidate and its check. Any future plan to reuse queue evidence on main must explicitly bind its producer and candidate, and requires its own authorization.

## Reuse

Run `ci_select_landing_evidence_only_skips_a_matching_push` and the `ci_variables` test module using the existing Rust implementations. The selector fixture exercises matching and mismatched authorization. The oversight fixture verifies the absence and presence reports. Base source already includes both guards, so the card requires no repository write and no replacement Python selector.

## Tests

Run both Rust targets and confirm they execute the fixture cases. For the legacy live path require `tested=true` with the successful full run and attempt in the receipt and verify the fast jobs and `ci-gate` passed. For queue-only use confirm the full job ran on the actual merge-group candidate. Record the observed mode, rather than inferring a variable is unset from the historical sample.

## Non-goals

Repository configuration belongs to the authorized owner. Queue-candidate CI evidence reuse is a separate policy scope under its own decision.

## Acceptance

Record both fixture summaries, the actual repository landing mode and the evidence in the header. If an active legacy producer needs configuration, its authorized change and first witnessed push are required to close the item.
