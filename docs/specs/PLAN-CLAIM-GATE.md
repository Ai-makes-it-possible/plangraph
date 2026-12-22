# PLAN-CLAIM-GATE

- plan_source. D-7457 and pipeline-plan-1112/1114, revised by the owner order and pipeline-plan-1116. Source identity SHA-256 fae1a02b71798c07d08c01cdba9af57452bcbd5626359847bcbce0a157e501b2.
- base commit. b1c4eeed2d161168bef9beb39fb09daee0485c49
- card SHA-256. 6e07ccbeaeaead81353c27002e8e0d98be6a939949d68bf0c80c5a58337a76c5
- tree SHA-256. 17fdd268e846e3373c986823e8ea3d0c9ccfd92a13cdee8fee9cc6d714e239fd
- evidence_after_deploy. Retain actual project counts on an authorized copy, the rollout decision, one automatic refresh receipt and the refusal of an enforced missing spec.

## Objective

Require a current implementation spec with automatic batch refresh, reusable confirmations and continuity for started work. Implementation remains held until the overseer reads this revision.

## Decision sources

- D1. D-7457 supersedes D-7291's definition-time spec rule and the full-spec planning rule in LE-ITEMS-ACCEPTED-AND-CLAIMED-WITHOUT-A-SPEC. Define and plan may omit the spec. A light plan records goal, area, done criteria and dependencies.
- D2. Pipeline-plan-1116 and the owner order of 12-22 at 08:43 UTC govern freshness, automatic refresh and continuation. The earlier any-path comparison found 310 stale of 324 main specs, including 126 of the 134 whose bases were only 12 to 24 hours old. Apply the code-path and confirmation-window rules before judging launch capacity. Keep the original spec-only landing distinction from `25c69d8f7`.
- D3. Plangraph enforces on first activation only after the overseer has read this revision and the GO-REQ passes the claimable-count stop rule. Other projects default to notice with one protected Keeper setting per project and may enforce only after their counts are reviewed. The spawner follows Keeper's announced project setting. A reachable older Keeper that does not announce the gate gives notice. An unreachable Keeper refuses a new keyed writer admission with `spec_gate_unavailable`. Existing resume/fix/review entry points continue recorded work under their stock authority and ownership checks. D-7207 requires Rust only.

## State and ownership

### Freshness and confirmation

Check only new implementation claims and first starts. Resolve the project's protected main reference using Keeper's registered Git source. On a full evaluation, read the canonical spec, card and tree at one pinned tip T and validate the shared packet and its base. A missing trio or invalid packet is `needs_spec`. A work key with no canonical spec is always refused at an enforced implementation gate, including after any attempted receipt or override. It becomes eligible only after a complete reviewed spec lands on main. A working-tree file, an uncommitted draft and a refresh receipt cannot stand in for a missing spec. Interpret this refusal within the rollout modes above, so legacy and notice-only clients still report the result without imposing enforcement.

Compare only declared code paths from the validated read/write scope. Use Git tree entries, including type and mode, to compare at the recorded base and T. Ignore content changes in shared files, documentation, Markdown, TOML manifests, docs-map fragments, changelog, and files named `main.rs`, `lib.rs` and `mod.rs`. Apply these exclusions before deciding what paths make the spec stale, also within declared directories. A declared path that used to exist and is now gone always makes the spec stale, including excluded file types and renames. A path already declared for creation and absent at both pins is not a disappearance. Require a real base ancestor. A bounded fetch may fill shallow history, otherwise report `spec_stale` with `spec_base_unavailable` or `spec_base_not_ancestor`. Include exact changed code and missing paths, with rename destinations where Git can associate them. Inspect Git objects without treating local checkout contents as evidence.

A validated confirmation stores project, key, T, the three immutable main blob IDs, recorded base, declared-path presence at T, server confirmation time and provenance. It is valid for 24 hours from server confirmation time for a new claim and first start. During the window check presence of the canonical trio and declared paths that existed at T against current protected main. Do not recompare contents or require a new confirmation each time main advances. If a declared path vanishes, invalidate immediately and report it. First launch uses the confirmed packet, scope and claim/session binding through the normal start receipt. On expiry run the full evaluation again. An unreadable protected ref, incomplete presence read or malformed confirmation cannot admit an enforced start. Resolve the tip and perform bounded Git reads outside the writer lock. Recheck project setting, item/definition and receipt validity on committing the lease or first-start admission.

### Automatic batch refresh

Keeper keeps a deduplicated `spec refresh due` list by project and canonical key. Emit `needs_spec` or `spec_stale` and add/update the list on an actual preflight finding. Ready remains read-only and displays otherwise-ready work with these findings. Feeder and the hand writer-launch command start one spec-refresh run for the batch and then reattempt admission. Both use Keeper to atomically reserve one refresh run for the affected key set. Overlapping or repeated requests reuse the active run or join its result. Record the parent batch, current request, refresh run and scoped leases; resolve expired ownership through the normal claim/lease mechanism. Run refresh before reserving an implementation lease when possible. A definitive refusal never starts an implementation process. If any batch member is waiting on a spec PR, wait without spawning part of the blocked batch or holding new implementation leases for it. Reports separate the refresh phase from the implementation phase.

Any role already authorized to claim the item can obtain the spec-only lease directly from Keeper, with no router or confirmation step. Authorize and fence the lease by key, holder and refresh run. It covers only the canonical spec, card and tree. Use existing scoped write admission so a spec-only lease never admits a code writer or files outside that trio. A user flag cannot assert a valid refresh or override the implementation check. Release the refresh lease after receipt commit, verified spec landing, or a definitive failure. A lost response is reconciled by reading the saved refresh run and its receipts before retry.

The refresh run pins current main at T. Validate and render the existing packet, compare the existing contract and path list to current source, and recheck any newly missing paths. If the contract and path list still hold, record a Keeper refresh receipt with T, the three main blob IDs at T, the authenticated refresh run ID and server time. The receipt authorizes an unchanged design under the same 24-hour rules. Update the Markdown base line to T and maintain valid card/tree digests as a metadata patch for the implementation branch. Apply that patch to the intended worktree only if the expected preimage still agrees, and include it in the batch's own pull request. The implementation claim need not wait for that metadata patch to land. The refresh result never masquerades as implementation delivery. A changed design, changed path list, or entirely missing packet goes through the normal reviewed spec PR and must land before the implementation claim. Keep the due entry actionable until the receipt or landed packet is valid. An aborted refresh provides no confirmation.

### Existing work

At cutover mark every currently live implementation claim as started, even without a saved run record. Persist holder, key, epoch and batch or claim association in the same protected cutover boundary. Existing leases and their expiry stay intact. List existing claims with findings without interrupting them. A new lease after expiry for the same holder on the same already-started batch is continuation. Resolve that association from Keeper and the saved batch identity, or the cutover record when that original claim had no run record. Rebind the new epoch only after ordinary claim checks pass. A different holder, different batch or release unrelated to lapse does not inherit continuation. Preserve the ran/not-started distinction for new claims after cutover, and refuse caller-supplied continuation markers. Resume, fix and review of proven started work never require a new spec confirmation and still use existing authorization and lease rules.

## Call paths

- E1. Bind the evaluator to Keeper single, batch and phase-worker claims at `src/plangraph/keeper/store_verbs.py:169`, `src/plangraph/keeper/store_verbs.py:192`, `src/plangraph/keeper/store_verbs.py:261` and `src/plangraph/planner/worker_claim.py:110`. Use the native claim binding at `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/claim.rs:24` for authenticated admission, due list, spec-only lease and receipt dispatch. The announce, refresh reservation and lease purpose are Keeper-owned. Keep direct define unchanged at `src/plangraph/keeper/store_create.py:138`.
- E2. Spawner admission at `rust/pg-spawnd/src/lane_admit.rs:107` and `rust/pg-spawnd/src/lane_keeper.rs:39` consumes Keeper's capability and result for all keyed members. With an announced enforced gate require a current confirmation or a verified continuation. A successful older Keeper response with no capability gives notice and preserves older launch behavior. An unreachable Keeper, timeout or malformed reply from a gate-aware server refuses fresh admission. Existing lane override does not override this result. The legacy wrapper already uses the native admission seam at `src/plangraph/spawner/overflow.py:884`.
- E3. Native writer first execution in `rust/pg-spawnd/src/native_writer_commands.rs:163` and `rust/pg-spawnd/src/native_writer_commands.rs:274` consumes the same Keeper result. Native batch claim goes through `rust/pg-spawnd/src/native_batch_services.rs:160`. Reuse protected run/claim identity and saved-session resume at `rust/pg-spawnd/src/native_writer_commands.rs:239` for continuations. At the final launch boundary apply only the presence and time checks for a live confirmation. Never admit a fresh process under an invented resume marker.
- E4. Feeder at `rust/plangraph-cli/src/feeder/workflow.rs:35` and `rust/plangraph-cli/src/feeder/adapters.rs:362` consumes the due list and joins or starts one refresh for all affected batch keys through the same batch operation as the hand launch. Use the existing spec loader at `rust/plangraph-cli/src/feeder/specs.rs:8` for independent write-scope overlap checks. Avoid a second freshness evaluator and preserve existing uncertain-launch ownership.
- E5. Hand launch through `rust/plangraph-cli/src/writer_launch.rs:19` and `rust/plangraph-cli/src/plan_order_launch.rs:28` waits for the same batch refresh result before launching implementation. The direct fleet/external entries at `rust/pg-spawnd/src/session/external_run.rs:24` and `rust/pg-spawnd/src/session/external_run.rs:122` must consume announced policy at the trusted start boundary and may return a refresh-due result to the caller.
- E6. Add `plangraph spec refresh --batch FILE` to the existing Rust command at `rust/plangraph-cli/src/spec/mod.rs:12`. It accepts existing specs on protected main, resolves their base and validates the canonical packet before asking the existing-spec refresh worker for an unchanged or changed design result. Check project, allowed spec paths, original blob preimage, source changes, normalized contract/path-list equivalence, run identity, scope and receipt. Pin the new Markdown base line to T, re-render after digest validation, and return the metadata patch and Keeper receipt for unchanged work. If the contract/path list changes, produce normal reviewed spec changes and wait for main. If the spec is absent, use the new-spec creation flow. The new-spec-only `plangraph spec batch check` continues to refuse already-specified keys. Existing-spec refresh never invokes that check. No interactive confirmation.
- E7. Bind ready and read-only `plangraph spec claimable-counts --keeper-url COPY_KEEPER_URL --json` at `src/plangraph/keeper/store_read.py:55` and `src/plangraph/keeper/store_read.py:242`. Report ready, claimable, needs_spec, spec_stale, valid confirmations, existing live claims with findings and due queue by project. Record both the baseline and the projected enforced policy on the same authorized copy, with the same pinned tips, fixed clock, stored confirmation ages, continuation facts and ordinary eligibility. Do not synthesize successful refreshes to fill missing receipts. The GO-REQ must stop rollout if plangraph loses strictly more than one-third of its baseline claimable keys, and the overseer decides what follows. Include per-project counts and separate reasons. Other projects stay on notice pending counts review.

### Skill wording in the implementation change

Replace the spec-creation planning requirement with:

> An item can be defined or planned before its spec lands. Describe its goal, area, done criteria and dependencies. For implementation, Keeper checks the committed spec when a claim or first start is new. A batch with due specs gets one automatic refresh. For unchanged design, use the Keeper receipt for up to 24 hours unless a declared path vanishes, and carry the new base line in the implementation pull request. Changed design or scope and new specs must land separately first. Started work continues under the existing claim and session rules.

Add to the oversight skill:

> Read baseline and projected claimable counts per project using the code-path and 24-hour confirmation rules. Report missing and stale specs separately. Stop the rollout if plangraph loses more than one third of claimable keys and let the overseer decide. Other projects remain on notice until their counts are reviewed. Existing live claims and qualifying same-holder continuation stay eligible under the existing ownership rules.

## Reuse

Share the canonical parser with `rust/plangraph-cli/src/spec/render.rs:13`. Keep one Rust evaluator in Keeper for claim, launch, refresh, ready and counts. Reuse the native lease/claim and session boundaries for spec-only purpose and authenticated continuation. Spawner and feeder transport the result. Persist refresh reservations, due entries, spec-only scope, cutover associations and confirmations in a native Keeper relation under the existing write transaction. Register the additive schema through the protected Rust keeper-restart migration path and its effective-version reader. Keep existing run evidence as a read source. The gate has no dependency on deployed status or deployment settlement.

## Tests

- X1. E1, changed. cargo target keeper_spec_claim_gate::define_and_claim_use_protected_current_spec. Asserts B1's define without spec, new single/batch/phase-worker refusals, spec-only claim for ordinary claim roles and exact trio scope.
- X2. E2, changed. cargo target lane_admit::keeper::first_launch_refuses_each_unready_batch_member. Asserts B2's announced enforcement, older-server notice and unavailable Keeper refusal before process start.
- X3. E3, changed. cargo target native_writer::fresh_native_writer_checks_spec_but_same_epoch_resume_continues. Asserts B3's first start within 24 hours despite a newer tip, cutover without a run record, proof of same-holder continuation after lapse, and refusal of a different batch or holder.
- X4. E4, changed. cargo target feeder_specs::feeder_preserves_spec_refusal_and_releases_unstarted_claims. Asserts B4's single refresh per batch including concurrent retry, wait for changed design or missing spec to land, and uncertain start lease preservation.
- X5. E5, changed. cargo target writer_launch::hand_and_external_entry_go_through_writer_admission. Asserts B5's hand launch starts one refresh before implementation and uses the receipt without waiting for the metadata patch to land.
- X6. E5, changed. cargo target pg-spawnd::session::lane_tests::external_first_launch_cannot_bypass_spec_policy. Asserts B5's direct/external refusal and trusted start admission.
- X7. E6, changed. cargo target spec_tools::refresh_existing_spec_from_a_pinned_shallow_repo. Asserts B6's existing-spec refresh, code-path and shared-file differences, expiry, immediate missing-path refusal even for shared files, shallow failure, and the base line and receipt after unchanged-design refresh.
- X8. E7, changed. cargo target keeper_spec_claim_gate::ready_and_counts_report_spec_findings_without_revoking_leases. Asserts B7's per-project counts and findings under the fixed clock, legacy continuation and strict threshold on each side of one third.

| Check | Test file | Marker |
| --- | --- | --- |
| X1 | `rust/plangraph-cli/tests/keeper_spec_claim_gate.rs` | changed check, new Rust test |
| X2 | `rust/pg-spawnd/tests/lane_admit/keeper.rs` | changed check, new Rust test |
| X3 | `rust/pg-spawnd/tests/native_writer.rs` | changed check, new Rust test |
| X4 | `rust/plangraph-cli/tests/feeder_specs.rs` | changed check, new Rust test |
| X5 | `rust/plangraph-cli/tests/writer_launch.rs` | changed check, new Rust test |
| X6 | `rust/pg-spawnd/src/session/lane_tests.rs` | changed check, new Rust test |
| X7 | `rust/plangraph-cli/tests/spec_tools.rs` | changed check, new Rust test |
| X8 | `rust/plangraph-cli/tests/keeper_spec_claim_gate.rs` | changed check, new Rust test |

## Non-goals

Implementation stays held until the overseer reads this amended text. Preserve existing protected-main, spec-review, ownership and placement authority. Production activation requires the GO-REQ counts comparison. Never patch Python or start a writer for this spec revision.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Define accepts no spec. The enforced gate refuses missing/stale work. A normal claim role can acquire a lease limited to the three spec files. | X1 |
| B2 | E2 | Announced enforcement refuses as instructed, an older live Keeper gives notice, and unreachable Keeper refuses a new keyed start. | X2 |
| B3 | E3 | A current confirmation spans main movement. All cutover live claims count as started and verified same-holder lapse recovery continues the batch. | X3 |
| B4 | E4 | One refresh run serves the whole batch. Changed design and missing specs wait for a spec PR before implementation. | X4 |
| B5 | E5 | Hand and direct starts use central admission. Unchanged refresh permits the batch without prior landing of the metadata patch. | X5 X6 |
| B6 | E6 | Existing-spec refresh bypasses new-spec-only refusal, writes the pinned base line and a bound receipt. Shared-file contents are ignored and disappeared paths invalidate immediately. | X7 |
| B7 | E7 | Ready retains flagged items and copy counts report before/after eligibility with separate reasons. Exactly one third loss passes the stop rule and greater loss holds rollout. | X8 |
| I1 | E7 | The overseer reads the amended spec and receives the GO-REQ counts before activating enforcement. | judged: actual data requires a sanctioned copy / verify code-path and 24-hour classification, per-project counts and the one-third rule / reviewed spec and sanitized count output with recorded rollout decision |
