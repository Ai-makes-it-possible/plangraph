# LE-DRAFT-LANE-PR-TO-MAIN-GETS-GREEN-CI-GATE-WITHOUT-TESTS

- plan_source. Supplied item plangraph:LE-DRAFT-LANE-PR-TO-MAIN-GETS-GREEN-CI-GATE-WITHOUT-TESTS, priority 8, review tier high. SHA-256 ebe8ebfabafcb3b1f104a0384d4424de89a2a799590bdc481fcf5b1bbbf52619 of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. e6bc153587b8195f5da10a168341a126e547e1986693b64db7de2001686ee787
- tree SHA-256. 55675fc1d034dc8f84ee058283b28d8849b287ef1fe6884fcbb56f9f49af399c
- evidence_after_deploy. After the authorized workflow lands, record checks and run IDs for a draft targeting main, its ready event, and a second PR using the same head. Verify the source configured for the required check. No host deployment is needed.

## Objective

Only paths with real coverage can publish the required ci-gate check, including when a draft becomes ready.

## Decision sources

The supplied incident and `.github/workflows/tests.yml` show the shortcut currently supplies literal ci-gate and excludes ready_for_review. Preserve the distinct metadata and refused-dispatch names. A lane draft against main, a base edit, or ready_for_review uses the regular checkout, selectors and required gate. An ordinary lane draft against another base keeps the lightweight route and reports ci-draft-lane.

## State and ownership

Use one reviewed expression contract for the draft shortcut wherever Actions permits it to be shared. Where expressions must be repeated across job-name and step contexts, the test verifies predicate parity. Ensure every zero-test draft execution has a distinct published check name. Bind the effective job name to the same condition that actually takes the shortcut. Keep the exact required name and workflow source for regular runs. Verify that concurrency cannot make a ready event reuse the lightweight result.

## Call paths

Update tests.yml run naming, pull_request triggers, select and suite anchor, gate name, no-test step, checkout, verification and trailer conditions together. Treat this workflow edit as operator-class. The required Gate-Edit authorization is a landing gate.

- E1. Actual tests.yml expressions and PR event triggers.
- E2. Workflow job-name inventory.

- E3. Pinned full-suite policy and event trigger inventory.

## Reuse

Reuse the workflow condition checks in `ci_merge_policy.rs::draft_lane_admission_keeps_the_required_check_without_suite_selection` and the trigger and full-suite contract in `ci_merge_policy.rs::full_tier_needs_every_workflow_job`, and the pinned inventory in `ci_workflow_rules.rs::every_job_has_a_distinct_name_and_every_pinned_name_exists`.

## Tests

- X1. E1, changed. cargo target ci_merge_policy::draft_lane_admission_keeps_the_required_check_without_suite_selection. Asserts B1's observable result. A draft lane targeting main follows the regular path, a draft lane targeting another base reports only ci-draft-lane, and ready_for_review triggers the real gate. Include base retargeting and metadata edits.
- X2. E2, changed. cargo target ci_workflow_rules::every_job_has_a_distinct_name_and_every_pinned_name_exists. Asserts B2's observable result. Required job references and the regular ci-gate name are retained while the early draft variant has a distinct check name.

- X3. E3, changed. cargo target ci_merge_policy::full_tier_needs_every_workflow_job. Asserts B3's observable result. Extend the pinned trigger list and retain the full suite's guards.

## Non-goals

Protection-source settings are read during rollout. Any change to those settings requires its own operator decision.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A draft lane targeting main follows the regular path, a draft lane targeting another base reports only ci-draft-lane, and ready_for_review triggers the real gate. Include base retargeting and metadata edits. | X1 |
| B2 | E2 | Required job references and the regular ci-gate name are retained while the early draft variant has a distinct check name. | X2 |

| B3 | E3 | The full suite now triggers on ready_for_review and its required job and trailer policy remains intact. | X3 |

Mechanical check runs the exact existing cases listed in the card. Extend the changed cases before implementation and record their failing and passing results.

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
