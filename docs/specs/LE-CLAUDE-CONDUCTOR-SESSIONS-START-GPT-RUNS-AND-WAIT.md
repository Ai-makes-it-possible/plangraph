# LE-CLAUDE-CONDUCTOR-SESSIONS-START-GPT-RUNS-AND-WAIT

Resume existing writer sessions for fix rounds and count conductor waits

- plan_source. Supplied sb14-1102 item brief and the sb14f-1102 review order. Reviewed item specification SHA-256 b816d82235458ef83444510ed2b6db14b909e460d87f1d8e217aab37bee7382b.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 5dadd8061243bddb24496864aef8b931a701b9b197a29447e0c4ad0b7d2e536a
- tree SHA-256. 3da073b7d5972b759715ea1ae119b446a567b575fa36505b482390c7aba2c793
- evidence_after_deploy. Record one production day of served waits/polls, acknowledged resumes, new writer starts and alert counts by verified parent session. Require a positive count of resumed fix rounds and no Claude parent session exceeding the approved bound.

## Objective

Use the same resumable writer for fix rounds and measure per-parent spawn, resume and wait activity.

## Decision sources

D-7020 and rule 3.104 supply the reuse requirement. The recorded historical sample reports 58 starts, zero resumes and 690 wait calls. Current `skills/batch-writer/SKILL.md` already assigns the fix round to the same writer. Extend its enforcement to parent sessions. The threshold must come from a comparable fleet baseline and its approved policy input.

## State and ownership

Key events by a verified principal and session pair, repository, sorted canonical item set and run identity. Count starts on admission, resumes on the existing acknowledgment and waits/polls when served. Record timed waits and immediate reads separately. Keep counters restart-safe and write an alert once per over-bound window without an acknowledged resume. Perform the intersecting-item check and run reservation in one Rust admission transaction, held until run ownership is recorded. The base `rust/pg-spawnd/src/lane_admit.rs::admit_lane` checks ownership but does not reserve a resumable-run lookup. Preserve its Keeper lane checks alongside the new serialized boundary. Remote and compatibility requests receive enforcement only through a verified Rust admission route. Return a stable resume hint identifying the prior run without creating another record. Distinguish terminal/unrecoverable runs and authorized replacements from resumable ones.

Generate one canonical docs-map fragment per source for `rust/pg-spawnd/src/conductor_activity.rs`, `rust/pg-spawnd/src/conductor_activity_tests.rs`. Each maps to `docs/SPAWNER.md`. The card glob authorizes the generated map filenames.

## Call paths

- E1. Enter the verified native writer launch through `rust/pg-spawnd/src/spawn.rs::spawn` and combine the resumable-run admission with `rust/pg-spawnd/src/lane_admit.rs::admit_lane`. Resume acknowledgment continues through the existing native path. Hold the same admission guard from decision through ownership persistence so concurrent launches cannot claim one scope twice.
- E2. Create a verified parent context at the approved Rust transport boundary in `rust/pg-spawnd/src/serve.rs`. Pass it explicitly through `rust/pg-spawnd/src/tools.rs::dispatch`, which has no such parameter at the base. Count only requests actually served under that verified context. Keep unauthenticated legacy calls out of per-parent totals and enforcement. Keep the context-free dispatch and spawn wrapper signatures for existing callers. Make those wrappers delegate to the same internal paths with an absent identity. Only the authenticated service invocation passes a verified identity.
- E3. Report restart-safe parent counters through the current spawner readback. Route a Keeper alert only through the approved owner and threshold.

## Reuse

Use `rust/pg-spawnd/src/native_writer_remote_resume.rs::acknowledged` for resume credit, `rust/pg-spawnd/src/records_inventory.rs::checked_runs` for existing records, and the canonical lane keys and Keeper checks in `rust/pg-spawnd/src/lane_admit.rs::admit_lane`. The compatibility writer gets its verified `keeper_parent_principal` from Keeper in `src/plangraph/spawner/overflow.py:973`. `src/plangraph/spawner/notify.py:452` obtains a session label from caller data. Preserve those as reference inputs. A record's parent, card field or claimed MCP session is insufficient proof of the identity making the current request.

## Tests

- X1. E1, changed. cargo target native_resume_route::same_parent_writer_spawn_requires_resume_for_overlapping_item. Asserts B1's result. File `rust/pg-spawnd/tests/native_resume_route.rs` (new). Admit a fixture writer, race two duplicate spawn calls and require the resume hint and original record. Confirm authorized replacement and different parent cases preserve existing admission. Drive the Rust spawn request with the verified transport fixture. A caller-supplied parent label cannot claim another session or affect its counters.
- X2. E2, changed. cargo target pg-spawnd::conductor_activity_tests::parent_activity_counts_only_served_calls_and_acknowledged_resumes. Asserts B2's result. File `rust/pg-spawnd/src/conductor_activity_tests.rs` (new). Replay wait/poll/status call identities and restart; confirm parent isolation and no resume credit for refusal. Reject mismatched and caller-supplied session claims and distinguish anonymous legacy requests.
- X3. E3, changed. cargo target pg-spawnd::conductor_activity_tests::conductor_alert_uses_the_published_baseline_bound. Asserts B3's result. File `rust/pg-spawnd/src/conductor_activity_tests.rs` (new). Test exact-bound/over-bound behavior, deduplication, reset, and missing baseline as observation-only.

## Non-goals

Card selection, model subscription policy and caller authorization remain with the active spawner policy.

## Acceptance

After activation, run the exact Rust selections below and compare one day of production evidence with the selected baseline policy. Record the decision and measured bound before enabling alerts.


- `cargo nextest run --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test native_resume_route --no-tests=fail -E 'test(=same_parent_writer_spawn_requires_resume_for_overlapping_item)'`
- `cargo nextest run --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd --no-tests=fail -E 'test(=conductor_activity_tests::parent_activity_counts_only_served_calls_and_acknowledged_resumes)'`
- `cargo nextest run --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd --no-tests=fail -E 'test(=conductor_activity_tests::conductor_alert_uses_the_published_baseline_bound)'`

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | An active resumable write scope returns its owned run as a resume hint before another starts. | X1 |
| B2 | E2 | Served requests and acknowledged resumes are counted once per parent session. | X2 |
| B3 | E3 | An approved bound drives one routed alert for repeated waits without a resume. | X3 |

## Questions

- Who supplies the authenticated parent session assertion? Option A (default) would require the approved session-service identity and Keeper principal binding before dispatch. Option B would keep legacy transport observation aggregate-only while the operator scopes a Rust migration.
- What fleet baseline authorizes the wait threshold? Option A (default) would gather a representative day and publish the threshold before activation. Option B would extend a sparse sample.
- Which exception and alert routes are authorized? Option A (default) would require a recorded operator override for replacement and the existing authorized oversight delivery path. Option B would collect counts while the operator records a different owner and typed route.

## Activation

The current card forbids every implementation edit until an approved activation revision removes the temporary denial and enables the exact checks. The write set records the candidate scope for review.

Before dispatch, the operator must identify the trusted Rust transport assertion and its owner for both the parent principal and session. Record the production routes where that assertion is available, along with the agreed scope for legacy or anonymous callers. Keep the card check blocked pending that decision. The trusted context must cross the serve, tools and admission boundaries named in the card. A decision that needs a new transport or Python call-site migration requires a new reviewed scope before activation.
