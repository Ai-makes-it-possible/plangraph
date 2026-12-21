# Account for every ready part under bounded overlap deferral

plan_source: Supplied item `plangraph:TRAIN-PARTS-DISJOINT-WITH-BOUNDED-DEFERRAL`, sb4 order, 2026-12-21 10:33 UTC.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: d1f35ecb33d05cce60496e25fa41267698b0decbae970ee2053138ec644778bf
tree SHA-256: f2870926ec35aa4db05a2396dc7f5cafffd6d509d0fc51957e335bd2788acd67
evidence_after_deploy: On an authorized replay or rollout, report shared-path pair fraction, longest overlap or target wait, conflicts and every above-target candidate's reason.

## Objective

Record a verifiable disposition for every ready part and readmit overlap-deferred parts within the authorized bound.

## Decision sources

Start only after routing records D-6679 decision 5, `plangraph:LAND-ROLLOUT-SHADOW-CUTOVER` has landed and `plangraph:LE-APPEND-ONLY-FILES-RECONFLICT-EVERY-PR` and `plangraph:TRAIN-SELECTION-MODEL` prerequisites are satisfied. A shared path is a path both parts change against the same base, including documentation. Use the unfiltered path set from `rust/plangraph-cli/src/land/build.rs::part_paths` (lines 113–139). The source-only filter in `part_path_owners` and `shared_part_paths` (lines 86 and 99) continues to serve those callers. `rust/pg-train-model/src/dynamics/rules.rs` captures policy (a) and alternative target/overlap choices. The hard cap is 100. Verify landed parents from recorded inclusion and retained contribution, using the train-10 revert reproducer described in the item.

## State and ownership

Persist each distinct settled selection position and each head's overlap/target deferral age in the coordinator's current journal. Failed freezes, retries and dry runs don't advance age. Keep age for unchanged heads across restart. Reset on successful inclusion or deliberate withdrawal. Record all READY decisions against the frozen snapshot, including the blocking part/path for Overlap, configured target for Target, capacity for Cap, a concrete unlanded parent and existing conflict reasons. Keep dependency-closed stacks. Due work is prioritized ahead of discretionary overlap decisions, subject to the configured target, hard cap and independent blockers.

## Call paths

Compute from the authoritative READY selection before build and recheck at `rust/plangraph-cli/src/land/build.rs::verify_manifest_with`. Preserve all READY dispositions in `rust/plangraph-cli/src/land/train.rs::Manifest`. Reject a missing, duplicate or inconsistent disposition. Extend the existing parent check in `train.rs` to reconcile delivery evidence and revert state, with ancestry as corroboration. Return a restored or re-reviewed head through the same readiness path. Use `rust/plangraph-cli/src/land/tick_plan.rs::finish_plan` for the single durable update after a selection is committed.

## Reuse

Add the workspace `pg-train-model` path dependency to the landing CLI and update the lockfile. Adapt the pinned production snapshot to `pg_train_model::dynamics::Pool` and call `choose` and `place`, re-exported by `rust/pg-train-model/src/dynamics/mod.rs`. Map `Left` to the manifest and independently replay the decisions in the verifier. Reuse Git path replay, manifest freeze equality and `rust/plangraph-cli/src/land/admission.rs::select`. Keep path filtering in its existing callers.

## Tests

- `bounded_deferral_nine_common_path_parts_land_one_one_seven` drives the builder with policy (a), including a shared documentation path.
- `bounded_deferral_caps_101_due_parts_with_one_cap_reason` uses `target = cap = 100` and checks stable ordering and reentry of the last part. With a lower target, the model returns Target after the target is filled even for due parts (`rust/pg-train-model/src/dynamics/rules.rs:98`). Add `bounded_deferral_matches_model_at_target_and_cap` to compare both cases at the production selection and verification doors.
- `bounded_deferral_verifier_requires_every_ready_reason` deletes or alters a disposition after build and proves refusal.
- `bounded_deferral_persists_age_and_refuses_reverted_train_10_parent` restarts between selections and uses a parent included then reverted while its SHA remains an ancestor.

| Test file | File change | Test IDs and status |
| --- | --- | --- |
| `rust/plangraph-cli/src/land/deferral_tests.rs` | new | new `bounded_deferral_nine_common_path_parts_land_one_one_seven`, `bounded_deferral_caps_101_due_parts_with_one_cap_reason`, `bounded_deferral_matches_model_at_target_and_cap`, `bounded_deferral_verifier_requires_every_ready_reason`, `bounded_deferral_persists_age_and_refuses_reverted_train_10_parent` |

## Non-goals

The rule does not take effect early, retire append-only handling or change the current merge-queue authority.

## Acceptance

Run the card command and compare matched replay windows against the stated 169/295 pair baseline. Report the chosen bound and actual age at inclusion, conflict count, oversize reason, and any dependency blockers separately.

Before dispatch, derive each docs-map filename from the exact source path in its tree row and resolve the placeholder in the executable card and matching tree (`CONTRIBUTING.md:517`). The public specs retain the descriptive placeholders. A placeholder is a planning reference and grants no write access.

## Open questions

- Which deferral policy and target are authorized? The options are policy (a), due after two recorded exclusions as illustrated by the 1/1/7 fixture, or another modeled policy with its own explicit bound. Default for the replay: policy (a). Routing records the production target and activation.
- Does a reseated head inherit age? The options are reset on any head change, or carry it forward with verified continuity of the part and path set. The proposed default is reset on head change, retain age across a restart of an unchanged head.
