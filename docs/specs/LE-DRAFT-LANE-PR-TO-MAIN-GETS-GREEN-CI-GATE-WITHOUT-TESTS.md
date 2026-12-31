# LE-DRAFT-LANE-PR-TO-MAIN-GETS-GREEN-CI-GATE-WITHOUT-TESTS

- plan_source. Supplied item plangraph:LE-DRAFT-LANE-PR-TO-MAIN-GETS-GREEN-CI-GATE-WITHOUT-TESTS, priority 8, review tier high. SHA-256 efaef9ec887a1ba4bb1205f784b3d735bc0bbb5c490dbc2128a276cad7cb7340 of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. 17fb26f3f5dbbe333bc9db67783aa08cc7cfc72668958b543bfdb31ea34cdd6d
- tree SHA-256. f822e325a2c3232ba98479dffdce3bc6b16180d88938af21977e1ab7ffcf91f2
- evidence_after_deploy. The workflow is live at merge. On an ordinary authorized main-target draft lane, record the run ID and required-check states showing green only when real CI passes. Attach the pre-landing required-source and passive same-head cross-PR records before closing.

## Objective

Draft shortcuts never publish the protected ci-gate check and ready-for-review triggers the real workflow.

## Decision sources

`.github/workflows/tests.yml` defines draft shortcut and regular gate steps. `land/go_verify.rs::OPERATOR_CLASS` covers the workflow file. The incident evidence dictates passive verification of the exact protected check name and publisher before landing.

Fetched main 43b11372 changes PostgreSQL fixture selectors in the workflow. Preserve those jobs and the full-tier job inventory. The current ready-event omission is unchanged at fetched main.

## State and ownership

Use one canonical shortcut predicate across contexts: pull_request event, draft status, `startsWith(github.head_ref, 'lane/')`, `github.event.pull_request.base.ref != 'main'`, and no `github.event.changes.base`. Keep the existing separate metadata predicate and precedence. On the next triggered run after any base retarget, compute the predicate from that event's current base. `edited` is not a current trigger; the next opened/synchronize/reopened/labeled/ready_for_review runs against its actual new base. Map shortcut executions to `ci-draft-lane` on every base where the shortcut applies. Pin the regular check name and GitHub App publisher from protection evidence. Guard concurrency so the ready event can start the full run even with pending shortcut work.

## Call paths

Update run naming, ready_for_review in pull_request types, select and suites condition, gate name, no-test step, checkout, computed GO and trailer conditions together. Align the existing Rust CI workflow and full-tier policy fixtures with the condition, preserving all other gates. Before implementation dispatch or landing, the authorized operator reads the required check context and publisher and observes existing same-head cross-PR check-run records. Record whether GitHub treats the same published check as eligible in both contexts and which event/source determines it. If evidence is unavailable or source differs, keep landing held. Use existing records and ordinary authorized PR observations for production evidence.

- E1. Workflow shortcut, checkout, select and trigger predicates.
- E2. Published job inventory and full-tier guard policy.

## Reuse

Use `ci_merge_policy.rs` and `ci_workflow_rules.rs` as the production workflow test surface. Keep dispatch-refused and metadata check names distinct.

## Tests

- X1. E1, changed. cargo target ci_merge_policy::draft_lane_admission_keeps_the_required_check_without_suite_selection. Asserts B1's observable result. Evaluate synthetic event fixtures against workflow expressions for main draft real path, non-main draft shortcut name, ready event real checkout and suites, and new target on next triggered event.
- X2. E2, changed. cargo target ci_workflow_rules::every_job_has_a_distinct_name_and_every_pinned_name_exists. Asserts B2's observable result. Assert regular required name, distinct shortcut name, unchanged required job inventory.
- X3. E2, changed. cargo target ci_merge_policy::full_tier_needs_every_workflow_job. Asserts B2's observable result. Assert the expanded trigger list keeps coverage, trailer and full-tier requirements.

Use the card command in the implementation checkout. Record the selected test count, red on the base, and green on the implementation. Offline fixtures use synthetic inputs.

## Non-goals

Protection settings changes require separate operator authorization.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Main draft uses the tested gate; non-main shortcut publishes a different name; ready event starts the real run. | X1 |
| B2 | E2 | Regular required name and full-tier safeguards remain pinned, with distinct zero-test check. | X2, X3 |

## Dispatch prerequisites

- Held at dispatch true

## Open questions

Release dispatch hold after the operator supplies required-context and publisher evidence and passive same-head cross-PR records. Options are verify the pinned source and proceed, or hold for authorization/evidence. Default hold. Gate-Edit for the exact workflow path and head is a separate landing-trailer prerequisite.
