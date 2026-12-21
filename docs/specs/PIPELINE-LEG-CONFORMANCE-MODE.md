# PIPELINE-LEG-CONFORMANCE-MODE

- plan_source. Supplied item contract in spec batch sb6. Plan M2, D-r and KE1. SHA-256 of the supplied title 6e162ceaf8781cf92cd34eda3f26c9556e0f3bd88b1dc5f1b63af6473f7535a9
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 4e031e3c7d3e46d8baee3895f6ca7fad63c8839ad39610ad9788c40d51f34ab1
- tree SHA-256. 2040c6af779c451251a9d6688a7c99f97abf4bc50fceecfed802c3e794bb8067
- evidence_after_deploy. Record the independent KE1 comparison and a reviewed replay of all three modes. Publish a redacted mode/revision and attempted-leg audit only after separate rollout approval.

## Objective

Resolve planned writer and reviewer leg preferences once at G0 and apply the same off, warn or enforce result at every participating boundary.

## Decision sources

M2 and D-r relax job preferences only. Resolve the approved project configuration into off, warn or enforce with off as the default. Use typed project, role, planned leg/family, actual leg/family, owner order, attempt pin and provenance. A known explicit owner order and attempt pin bind in all modes. Carry the selected candidate and actual admitted serving identity, reject an unrecorded substitution, and apply existing authorization, privacy, repository tools, writer-overlap and independence checks at each actual attempt. A training or unclassified fallback receives zero private payloads. Compare KE1 with independent evidence before spec approval and map each claimed enforcement site to a pinned entry point. KE1 and the private project configuration evidence were not supplied in this checkout.

The independent KE1 comparison is an explicit design approval prerequisite. Check owner-order resolution, actual serve identity and attempt pins at every listed caller before accepting the write set or starting implementation.

## State and ownership

Pin one project mode/revision at the G0 attempt handshake. Route, Keeper and spawner accept the same immutable decision; a fresh attempt gets its own identity and explicit candidate checks. A mismatch under warn records planned and actual legs and families. Under off record the admitted actual leg. Under enforce reject the preference mismatch with a typed cause. Keep hard refusals ahead of payload delivery at target and on retry. A conformance refusal consumes no seat or payload; if a reservation already exists, use its existing cancellation/lease lifecycle. Relaxed review deviations remain pending until enforced per-part T2 coverage is available.

## Call paths

- E1. Use the G0 keeper and route entry where the KE1 readback confirms the current native bridge. Route returns the binding through placement.rs::route and native_spawn. Python compatibility sources are inventory only until their native handoff is confirmed.
- E2. Use spawn.rs::spawn and review_retry.rs for each actual attempt before any payload transfer. Preserve authority in leg_ref.rs::admit and seat_admission.rs::admit_review_route.
- E3. At native_writer_review_record.rs::record_review retain deviation evidence and the pending disposition. The protected per-part sink remains the source of T2 credit.

## Reuse

Reuse existing leg and family resolution, immutable attempt identity, privacy eligibility and review reservations. Do not use LegRefMode as a project preference switch without verifying its distinct role scope.

## Tests

- X1. E1, changed. cargo target keeper_leg_conformance::keeper_route_and_spawner_share_one_project_mode. Asserts B1's result. Replay accepted, warned and refused writer/reviewer preferences; absent project setting is off. Check revision binding and the pending review disposition until T2.
- X2. E2, changed. cargo target review_route_policy::actual_attempt_hard_guards_survive_every_preference_mode. Asserts B2's result. Assert zero private payload sends and rejection for training/unclassified fallback, owner-order or attempt-pin mismatch, silent substitution, overlap and unauthorized access on launch and retry.
- X3. E3, changed. cargo target keeper_leg_conformance::relaxed_vote_requires_enforced_part_coverage. Asserts B3's result. Record both planned and actual legs and a pending vote while an independent hard guard still refuses an invalid vote.

## Non-goals

Changing owner order, retry eligibility, privacy classes, writer locks, identity verification or review independence thresholds is outside M2.

Use Rust for behavior and tests. Apply D-7207 and use the D-7358 owner valve only to unblock a merge, limited to at most 10 changed Python lines per PR for deletions and one-line Rust calls.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test keeper_leg_conformance && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test review_route_policy`.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Replay accepted, warned and refused writer/reviewer preferences; absent project setting is off. Check revision binding and the pending review disposition until T2. | X1 |
| B2 | E2 | Assert zero private payload sends and rejection for training/unclassified fallback, owner-order or attempt-pin mismatch, silent substitution, overlap and unauthorized access on launch and retry. | X2 |
| B3 | E3 | Record both planned and actual legs and a pending vote while an independent hard guard still refuses an invalid vote. | X3 |

## Open questions

- Where is the protected project mode set after the KE1 comparison? Default: the G0 project's authorized configuration with a pinned revision. Option: a protected route policy entry if Keeper and spawner can consume the same identity.
- Which remaining compatibility entry points can consume the native bridge within D-7358? Default: dispatch only after a reviewed G0 native handoff and independent KE1 evidence. Option: split out an explicitly approved Rust migration prerequisite if a frozen path is still binding.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.
