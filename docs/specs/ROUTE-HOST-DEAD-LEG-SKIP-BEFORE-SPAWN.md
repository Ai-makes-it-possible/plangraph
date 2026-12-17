# ROUTE-HOST-DEAD-LEG-SKIP-BEFORE-SPAWN

plan_source: PLAN-pipeline-2026-12-17.v1.1.md §3.3 A9, §3.5, §7 and MAP2-plan-to-keeper.md
base commit: green main containing the bootstrap, or its pushed accepted head per D-7251. Repository inspection pinned to 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: 039d423692d568eaf1ebd3ddf7ccb466cde5f83954b632e951dc74367f49038c
tree SHA-256: 2d9064fee12bf1b233c995773aaef3b5424d7294d6a438140d78922ef5e7bce3
evidence_after_deploy: 14-day baseline and 14-day treatment statistics with coverage, eligible work and keep/drop decision

## Objective

Reduce repeated split-seat availability refusals per eligible head, part and route with a two-week controlled trial.

## Decision sources

- Accepted plan §3.3 A9, §3.5 and §7. MAP2 §1 links the dead-leg key and `a43e06c83` from pushed alpha. M1 §1 and plan review r1 show why raw envelope rates are unusable. 1,513/2,019 is all controller refusals per envelope, while 26/522 is the project envelope subset. Neither supplies the experiment denominator.
- Start on the stated PIPELINE-REVIEW-SLOT-BOOTSTRAP base. Reuse the pre-existing review health demotion in `placement.rs::route` and apply the scoped implementation, mapped docs and tests from `a43e06c83` where absent, folding its changelog entry into this item's fragment. The existing silent-streak policy remains separate from host availability.
- Use the split executor's measured manifest and effective host and leg. `src/plangraph/routing_support/leg_state.py:356` is `LegStateStore.leg_status` for ledger state, and `:736–777` is `LegAdapter.leg_status` for host discovery. The adapter reports a reason without generation or expiry. `placement.rs::route` selects and demotes legs (`:189–206`) and supplies route identity, while the Rust launch adapter supplies the typed host refusal. Validation errors, pin/family restrictions, quota, safety, queues, generic failures, timeouts and verdicts are ineligible.

## State and ownership

Use the existing lock and atomic-write primitives from the split-state journal. Give availability its own versioned storage key and lock. Hash a length-delimited tuple of canonical project/repository identity, full base and head, the prompt-independent part identity below, required family slot and effective host/leg/harness/model. Acquire the availability lock inside the executor's attempt lock, using one candidate lock at a time through admission and classification of its real prelaunch result.

The split executor derives part identity from the measured plan, using a distinct type tag and the ordered paths and hunk coordinates. For ordinary diff and file-summary parts include the digest of the measured patch bytes from `rust/worker-core/src/review_part_plan.rs:301–325`. For integration parts include their planner-generated name and ordered scope paths, including an explicit empty list for the pathless integration scope. Integration evidence includes criteria text (`rust/worker-core/src/review_part_integration.rs:248–285,316–335`), so its evidence hash belongs only to execution and proof. Leave duplicate structural identities within one plan unsuppressed. Exclude absolute part position, the whole manifest digest, explicit or inferred criteria digest, card, prompt, initial route candidate and run IDs from availability identity. The inferred criteria digest hashes the prompt (`rust/pg-spawnd/src/review_part_scope.rs:282–291`) and `rust/worker-core/src/review_part_plan.rs:45–48` hashes that field as part of the manifest. The execution journal continues using the exact payload identity at `review_part_executor.rs:80–90`. An actual scope change yields a new candidate. An unchanged diff scope keeps its identity if an earlier part splits. Recheck current route and eligibility before consulting availability.

`review_part_availability.rs` owns the Rust producer for version 1 availability observations. A row stores effective route identity, a fingerprint of its resolved non-secret catalog fields (host ID, leg ID, harness, model and provider), persisted monotonically increasing generation, observed and expiry UTC seconds, and a typed state of eligible, host-unavailable or unknown. Seed host-unavailable with the first typed E10 refusal. Reuse normal route resolution and the exact-leg result of `placement.rs::probe` for positive refresh. The existing Rust probe entry invalidates applicable negative rows immediately on successful same-host/leg observation, and a successful E10 spec advances the row to eligible. A changed route fingerprint invalidates the old generation. Expire negative evidence after at most 60 seconds and earlier if its existing readiness evidence ends. Missing identity, expiry, clock rollback or unknown results never suppress. On expiry the next candidate uses ordinary admission and refreshes from its actual adapter result. No background probing is required.

Check the locked row before `admit_group` and before inserting the durable attempt at `review_part_executor.rs:198,215–232`. An enabled matching skip advances to the next permitted leg without a reservation, run ID, attempt or failure debit. The first refusal follows today's real-attempt accounting and releases its reservation on the existing path. A restart reloads the independent observation. A missing row or failed observation save preserves normal dispatch. Default-off records eligibility and outcomes during baseline without affecting admission. The CLI manifest-only preview at `review_part_cli.rs:20–24` returns availability unknown because it has no resolved route. A supervisor preview with those facts can read a matching row without writing or reserving.

## Call paths

E09/E14/E15 supply scoped parts and routes. E16 evaluates suppression in the shared executor just before admission for split starts, resumes and retries. At E10 extend `LaunchAdapter` with an internal result distinguishing a prepared spec, a typed host-unavailable refusal carrying the original diagnostic, and other existing errors. Keep the error-only wrapper for unrelated callers. In the built-in adapter's exit-2 path, before lossily decoding, redacting or truncating the diagnostic (`launch.rs:269–285`), recognize exactly one complete newline-terminated refusal line. Require empty stdout, valid UTF-8, and an exact reason token `not_served_on_host` or that token followed by colon-space and nonempty detail, under exactly `unavailable: ` or `render_refused: `. These labels come from `src/plangraph/spawner/launch_spec.py:323–339,456–462`. Its formatter caps output at 300 characters (`:118–120`), so require the pre-newline line to be shorter than that cap. Match only the built-in trusted adapter, with exact request host/leg binding. Exit 10, extra or truncated lines, lookalikes, custom executables and ordinary errors retain the current diagnostic outcome.

Replace the error-only closures in both split routes: `review_part_families.rs:79–96` (explicit family dispatch) and `runs.rs:40–58,88–109` (adapter-discovered split). Pass the typed adapter result through `review_part_executor::run` and `review_part_launch::start`. The latter propagates the adapter refusal variant and carries patch preparation, admission and start failures as ordinary errors. Only the executor's first real adapter refusal may seed availability. In `Runs::spawn_using`, the initial adapter request still needs a successful spec to discover an implicit split, so an initial error remains the existing outward diagnostic and does not seed a part. Flatten the typed result at the non-split boundary only. E12 keeps its existing fallback behavior. Existing role, family, pin, evidence and override checks still govern alternative routes.

## Reuse

Use the existing split-state lock and atomic-save primitives, `review_part_attempt.rs::next_leg`, `review_part_executor.rs::run`, `placement.rs::route/probe`, and the existing silent-streak reporting. The typed E10 branch feeds the split executor. `spawn.rs:225–238` remains the legacy diagnostic fallback for non-split callers.

## Tests

- `availability_refusal_deduplicates_split_restart_until_revision_changes` drives the supervisor split spawn/restart. Omit an explicit criteria digest, keep measured geometry and route fixed, and issue concurrent retries with changed prompts and irrelevant card metadata. Assert that execution manifest and integration evidence digests change while the same diff and integration slots suppress without reservation, run or attempt debit. Repartition an earlier part and verify that an unchanged later diff scope still suppresses at its new position. A different part or changed scope and a different effective route remain eligible. Use a controlled production leg adapter and successful exact-leg probe to prove immediate recovery, then repeat with expiry.
- `availability_refusal_classifies_only_the_production_adapter` drives the built-in E10 adapter through a real host discovery refusal and normal success, then checks lookalike prefix, exit 10, truncated or multiline output and an untrusted adapter executable. Only the exact production refusal is eligible.
- `availability_refusal_reaches_executor_on_both_split_entry_points` drives explicit family dispatch and regular spawn with an adapter-discovered split. After a valid planning response where needed, give each path a real typed per-part refusal and retry. Both must write the same class of observation and suppress before admission. Equivalent legacy error strings from post-adapter failures must leave both routes unsuppressed.
- `availability_refusal_keeps_other_routes_and_ignores_unknown_facts` drives E16 with independent alternates, unknown/expired snapshots, explicit pins and non-availability refusals. Drive E14 CLI dry run separately and require unknown availability with zero mutations.
- `availability_refusal_observation_reports_delay_and_starvation` drives identical synthetic baseline and enabled cohorts through supervisor and decision telemetry, including a recovered route and one deliberately missed runnable part. The base lacks stable deduplication and paired observation.

## Experiment

Observe 14 complete UTC days before enabling and 14 complete UTC days with the flag enabled, using the same project/host cohort. The dispatcher produces one versioned JSON observation for each eligible part at first offer and each route attempt, including head, manifest/part, route revision, eligibility timestamp, actual start, real prelaunch refusal and suppression. An admitted item with no remaining family work is outside the cohort. Numerator is real typed availability refusals, denominator is unique eligible head/manifest/part, including those with zero refusals. Report paired per-project rates and matched route strata. Missing eligibility telemetry or zero baseline refusals prevents adoption.

Adopt only if refusals per eligible part fall by at least 20% relative to baseline, p95 eligibility-to-first-start does not rise, and there are zero starvation/delay cases attributable to suppression. Measure start latency from dispatcher offer to run-record start. A starvation event is an eligible part pending at 24 hours that the paired observe-only decision could launch earlier on the same recorded availability snapshots. Re-evaluate the ordinary route beside each post-change suppression without launching twice. Any eligible start suppressed or delayed, or refusal out of scope, means turn the experiment off immediately. Drop the change if the benefit or harm bound fails after the trial. Publication requires an external bundle of observation JSONL and a sanitized summary with coverage, counts and timings. No private records in Git.

## Non-goals

Changing quota reset policy, weakening reviewer selection, suppressing writer work or launching new seats for the control group are outside scope.

## Acceptance

Run the route tests, replay the authorized baseline bundle directory on the same decision code, then apply the experiment's adopt/drop rule. Functional readiness and the landing cut are independent of the observation windows.

## Write set

The card and tree name the complete implementation write set, including mapped documentation and tests. The card's check command is the local mechanical acceptance.

Ship with: none (independent observational window and rollback control)
