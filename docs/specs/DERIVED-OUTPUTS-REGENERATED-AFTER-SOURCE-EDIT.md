# DERIVED-OUTPUTS-REGENERATED-AFTER-SOURCE-EDIT

- plan_source. Supplied item plangraph:DERIVED-OUTPUTS-REGENERATED-AFTER-SOURCE-EDIT, priority 8, review tier high. SHA-256 bb99ffb07b3d29ffd45214c90807b99d937ce5d8df3758294dc8d205b930c182 of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. 9a6d0f89794db759f83a62a7298468ca8c26e3b18382c3a90f5e4f130d24ac64
- tree SHA-256. bd19dfac6b156d649affb29b3763dad3721cfc1d2300a781117ab5c51b7d9245
- evidence_after_deploy. The fixture proves the check and diagnostic locally. The report's rollout follows registration in its owning repository.

## Objective

A generated-output guard names the registered regeneration command when a source hash changed.

## Decision sources

The supplied incident is the regeneration requirement. `skills/experiment-pages/SKILL.md` identifies a generated numbers.json report. The specific report and its guard are absent on this base. Define a reusable guard for one registration passed explicitly by path. Use a JSON registration with output, sources and regenerate fields, holding respectively a relative generated file path, a nonempty list of relative source paths and a nonempty argv array. The output's source_sha256 object maps each registered path to the SHA-256 of its bytes.

## State and ownership

Read regular repository-relative files only. Reject escaping or malformed paths, missing source or output, duplicate sources and missing or invalid digests. Compare raw bytes. A hash mismatch fails with the source, output and invocation quoted for display. The check makes no filesystem mutations.

## Call paths

Add a `pg-policy --check-derived-output MANIFEST` branch in `pg-policy/src/main.rs::main` and document the registration format in the batch writer checklist. Exercise it against a temporary repository with a fixture registration.

- E1. pg-policy local checks through the existing temporary Git fixture.

## Reuse

Reuse repository path validation and guard CLI exit conventions. Keep generation with the existing producer.

## Tests

- X1. E1, changed. cargo target changelog_docs::validates_targets_and_hashes_at_the_committed_revision. Asserts B1's observable result. A registered source edit makes the generated output check fail and print the exact regeneration invocation. After regenerating, the same check passes. Malformed source paths and registrations refuse.

## Non-goals

Proposed follow-ups DERIVED-OUTPUTS-MERGE-REGENERATION and DERIVED-OUTPUTS-REPORT-REGISTRATION own the merge helper, reviewed command allowlisting and registering the originating report from its owning repository.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A registered source edit makes the generated output check fail and print the exact regeneration invocation. After regenerating, the same check passes. Malformed source paths and registrations refuse. | X1 |

Mechanical check runs the exact existing cases listed in the card. Extend the changed cases before implementation and record their failing and passing results.

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
