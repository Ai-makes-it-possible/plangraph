# LE-CLOSING-PASS-CLOSES-BUT-REPORTS-FAILURE-AT-ITS-TIME-LIMIT

- plan_source. Supplied item plangraph:LE-CLOSING-PASS-CLOSES-BUT-REPORTS-FAILURE-AT-ITS-TIME-LIMIT, priority 8, review tier standard. SHA-256 ae0e5e9e2bbbbf0ab54da7a171d23c1ba40565897862f86b7f494e925bafaa32 of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. 2cd33a7dfaf39b2fad33ef50d6a5555b76a23ecf587f39433982095017a14295
- tree SHA-256. a0680b24b71b37e020f5f7a61f78d6cf5e8222ec8e59cd7f97029183c0295ec1
- evidence_after_deploy. Preserve timing breakdowns from ten consecutive scheduled passes after the ordinary release, including any timeout. This slice establishes the baseline for the 180-second target.

## Objective

The scheduled closing pass reports elapsed time per stage and identifies where its budget went.

## Decision sources

`keeper_policy/refresh_preview/daemon.rs::run_pass` measures refresh only and the client spends time in preflight and the apply request. `merge_close/daemon.rs::close_limit` budgets the request. Use monotonic elapsed values rounded to milliseconds and keep existing budget and outcomes.

## State and ownership

The client owns one summary per invocation with preflight, apply request and total elapsed. The server measures refresh, batched apply, snapshot publication and cursor settlement separately and emits one timing row for scheduled requests, including stage and outcome on failure. Include durations in a successful reply. Leave unobserved stages absent and accept older server responses.

## Call paths

Use the new child module to keep stage receipt assembly outside the large server file. Instrument `merge_close/daemon.rs::run` and `refresh_preview/daemon.rs::run_pass` around their normal production boundaries. Emit the timing record alongside the existing closed-key rows and failures.

- E1. Scheduled merge-close against the transport fixture.

- E2. Native Keeper scheduled apply using the real server-stage fixture.

## Reuse

Use existing `Instant` deadlines, scheduled request discriminator, and `render` for the closed rows.

## Tests

- X1. E1, changed. cargo target merge_close_busy::keeper_scope_never_skips_or_repeats_a_pass_that_may_have_applied. Asserts B1's observable result. The timeout and success each produce one timing row with measured client stages. A successful server response preserves closed rows and carries server stage durations. No timeout is replayed.

- X2. E2, changed. cargo target plangraph_cli::keeper_policy::refresh_preview::daemon::scheduled_tests::scheduled_pass_closes_merged_items_and_records_the_deployment_as_a_duty. Asserts B2's observable result. A native scheduled pass measures every completed server phase.

## Non-goals

Proposed follow-ups MERGE-CLOSE-READS-BACK-TIMED-OUT-PASS and MERGE-CLOSE-SKIPS-UNCHANGED-REPOSITORY-SCANS own attributed timeout recovery and scan optimization. The ten-pass under-180-second target belongs to the optimization slice.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The timeout and success each produce one timing row with measured client stages. A successful server response preserves closed rows and carries server stage durations. No timeout is replayed. | X1 |

| B2 | E2 | A native scheduled pass measures every completed server phase and still reports the committed keys. | X2 |

Mechanical check runs the exact existing cases listed in the card. Extend the changed cases before implementation and record their failing and passing results.

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
