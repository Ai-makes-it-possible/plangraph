# KEEPER-STATE-DEPLOYED

- plan_source. pipeline-plan-1112 and D-7457, revised by pipeline-plan-1116. Source identity SHA-256 289a0bb016fd96e0acd13090fcae77456032c5c2e715056648859fece0257c6c.
- base commit. b1c4eeed2d161168bef9beb39fb09daee0485c49
- card SHA-256. 026163a5dae769dcfcb8953b779ccbcd24f72e0df33e737fd0eebd48cef0f048
- tree SHA-256. 935c1e6ac4fd048e9856d3761149edd826dad0a0c954a2c8d20121d6d601d7e4
- evidence_after_deploy. Retain copy-of-live counts and key lists, backup and startup/restore evidence, verified reaper requirements and the approved first named-close report.

## Objective

Close verified merges as done while installing the schema and read paths for independent deployment settlement. This is PR 1 of KEEPER-STATE-DEPLOYED. The [settlement packet](KEEPER-STATE-DEPLOYED-SETTLEMENT.md) defines PR 2 of the same item.

## Decision sources

- D1. D-7457 separates merge evidence from production evidence. Preserve built, tested and reviewed delivery on protected main, per-item delivery attribution from `31f2c1c9f`, the existing authority and waivers, and the historical cutoff for D-7295. Missing or unavailable deploy evidence cannot refuse a verified merge. A spec-only landing does not deliver the item.
- D2. Pipeline-plan-1116 authorizes the Keeper code. PR 1 backfills old done rows as deploy unknown and enables the merge-only policy for an overseer-approved named pass. Hold both scheduled paths throughout this slice.
- D3. Pipeline-plan-1116 accepted Q1 and Q2. An all-held item is done with holds and zero outstanding duties. An authorized router may retry the same failed landing after a clean readback. PR 2 implements both rules. Only confirmed installed revision ancestry loss or withdrawal of a hold used in settlement can move deployed back to done. Health failures yield a single incident per unit, host and activation and preserve deployed.
- D4. FEEDER-LIVE-ALL-HOSTS keeps its common 24-hour acceptance window. Review the exact reaper dependency pairs, persist deployed requirements and read them back before the first named close. This order does not lift any feeder or rollout hold. D-7207 keeps Python frozen.

## State and ownership

Keep `items.state=done` for both completed display states. Write the additive projection keyed by item, epoch and close event sequence. Store the landing set, duties and disposition there and reserve the native deployment audit relation for this and PR 2. The frozen fold rejects unregistered event types at `src/plangraph/keeper/events.py:159`. Keep existing event shapes and state values for legacy readers, and return `effective_state` and versioned `deployment` for new readers. Old snapshots with no projection show deploy unknown. Rich counts distinguish effective done and deployed and give their sum. PR 1 emits no deployed transition. Keep existing ordinary review, decision and answer close gates in force during PR 1. Only the authorized named merge-close gains the merge-only policy.

| From | To | Trigger | Evidence | Who may apply | Refusal or unchanged result | Event |
| --- | --- | --- | --- | --- | --- | --- |
| absent | open | define | Existing definition and graph checks | Existing project manager | Existing scope, duplicate or validation refusal | `item_defined` |
| open | claimed | claim, claim-batch, phase-worker lease | Eligible graph including required edge state | Existing claim roles | Wrong scope or state, unsatisfied edge or existing claim refusal | `claimed` |
| claimed | claimed | heartbeat or delegate | Current authorized epoch | Existing holder or authorized delegate | Stale epoch, expired lease or wrong role | `heartbeat` or `delegated` |
| claimed | open | release or expiry | Current ownership or expiry | Existing release roles or sweeper | Epoch or authority race | `released` or `lease_expired` |
| claimed | in_review | submit | Existing submission evidence | Current holder or delegate | Existing evidence and epoch guards | `submitted` |
| in_review | claimed or open | changes requested, withdraw, review reopen | Existing review or decision proof | Existing reviewer or router | Existing review and epoch guards | `changes_requested`, `review_withdrawn` or `item_reopened` |
| open, claimed or in_review | done | Authorized named merge-close | Verified pinned main landing, build, checks and review | Existing router with approved key list | Wrong lifecycle, scope, changed epoch, unverified/spec-only/reverted delivery or absent grant | Existing submit if applicable, evidence and `review_passed`, with native classification |
| in_review or existing decision/answer states | done | Ordinary passing review, decision or answer | Existing authority and proof. Verified landed review uses deployment projection | Existing reviewer/router/answer authorities | Existing non-merge close guards, including Live obligations | Existing `review_passed`, `closed_on_decision` or `answered` |
| done | done | PR 1 historical backfill | Existing done state | Protected migration | Respect epoch and keep original row and historical evidence | Native classification as deploy unknown |
| open, claimed or in_review | cancelled | Cancel or supersede | Existing reason, graph checks and repairs | Existing manager/router | Existing lock, role, dependency and epoch rules | `cancelled` and existing dependent edge repairs |
| done, deployed or cancelled | unchanged | Cancel or direct state write | Existing terminal status | No public setter | Existing lock or terminal refusal | Existing refusal audit |

PR 2 defines transitions involving deployed and failed-rollout reopen. Historical rows in PR 1 are deploy unknown even when old deploy evidence exists. For new closes, classify docs/test/CI/research-only work with no separate Live duty as nothing to deploy. Known obligations start pending. Infer duties from verified item delivery, the protected manifest and enrolled host roles. Do not infer live results from those inputs. Retired units supply no current duty. In a tranche, use independently attributable delivery paths and the verified source scope at the pinned main tip. A spec write set can corroborate attribution. Ambiguous shared paths get an explicit unknown attribution and never make every key owe every tranche unit. An unavailable manifest or registry never proves there is nothing to deploy.

Persist a required-state overlay for existing edges by source and target. The Rust adapter accepts an additive `depends_on_deployed` list at define/edit/apply_ops and requires each target also occur in the final ordinary dependency list. Strip the field before frozen Python validation and write the overlay in the same transaction. Keep it across compatible edits and remove it on edge removal. Expose both the legacy list and the overlay. Ordinary edges accept done or deployed. Explicit deployed edges require effective deployed, including at commit, in ready, critical path and blocked. A previous-release spawner receives ordinary lifecycle states while the new Keeper enforces the overlay before any lease write.

### Reader audit

The stored state stays done for Python and older clients. Use Rust bindings at the listed Python seams. Searches over the reviewed base used `git grep -nE 'state.*done|done.*state|TERMINAL|STATES?|snapshot.*state|State::Done' -- rust src tools skills docs deploy` and checked SQL, scalar comparisons and dispatch separately. The reviewed inventory counts 110 file rows that already read both states through stored done and 71 unaffected rows.


| Path | Base lines | Compatibility |
| --- | --- | --- |
| `docs/contract/keeper-contract-v1-routes.md` | 104, 242, 275 | needs change through the native seam or additive contract above |
| `docs/contract/keeper-contract-v1.json` | 60, 64, 67, 75, 91, 95, 101 | needs change through the native seam or additive contract above |
| `rust/plangraph-cli/src/keeper_policy/refresh_preview/release.rs` | 177–186 | needs change in the PR 1 authorized named-close path |
| `rust/plangraph-cli/src/merge_close.rs` | 155, 175, 198, 649 | needs change through the native seam or additive contract above |
| `rust/plangraph-cli/src/merge_close/daemon.rs` | 96, 100 | needs change through the native seam or additive contract above |
| `rust/plangraph-cli/src/merge_close/deploy_scan.rs` | 12, 152 | needs change through the native seam or additive contract above |
| `skills/plangraph-oversight/SKILL.md` | 40 | needs change through the native seam or additive contract above |
| `src/plangraph/keeper/api_routes.py` | 349, 567 | needs change through the native seam or additive contract above |
| `src/plangraph/keeper/snapshot_filter.py` | 108, 150 | needs change through the native seam or additive contract above |
| `src/plangraph/keeper/store_cards.py` | 34, 55 | needs change through the native seam or additive contract above |
| `src/plangraph/keeper/store_context.py` | 353, 362, 491, 499, 508, 603, 845, 855 | needs change through the native seam or additive contract above |
| `src/plangraph/keeper/store_create.py` | 357, 421, 698 | needs change through the native seam or additive contract above |
| `src/plangraph/keeper/store_ops.py` | 140, 278 | needs change through the native seam or additive contract above |
| `src/plangraph/keeper/store_read.py` | 19, 55, 104, 182, 202, 242, 266, 341, 435, 444 | needs change through the native seam or additive contract above |
| `src/plangraph/keeper/store_reopen.py` | 31 | needs change through the native seam or additive contract above |
| `src/plangraph/keeper/store_verbs.py` | 22, 169, 211, 261, 505, 557, 606 | needs change through the native seam or additive contract above |
| `src/plangraph/keeper/store_waiver.py` | 547, 601, 631 | needs change through the native seam or additive contract above |
| `src/plangraph/keeper/store_worker_helpers.py` | 120, 122, 143, 147, 220 | needs change through the native seam or additive contract above |

## Call paths

- E1. Bind named preview and apply in the existing native path at `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/named_close.rs:30` and `src/plangraph/keeper/api_routes.py:349`. Remove the deployment veto only for verified landed closes, using the existing close transaction and review primitives. Scope the change at `rust/plangraph-cli/src/keeper_policy/refresh_preview/release.rs:177` and its native caller at `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/release.rs:94` to the authorized named route. Keep the old receipt predicate for other callers. The named scope check at `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon/named.rs:86` honors the existing merge-close hold and recorded decisions. PR 1 must preserve the hold marker and keep both scheduled timers and scheduler dispatch off, including on service restarts and host sync. No background startup pass. With the marker held, require a recorded decision covering each exact approved key. Recheck the frozen merge and graph facts under lock before applying. Run `plangraph merge-close --dry-run --key PROJECT:ITEM --decision D-NNNN` with the approved keys, repeating the key flag for each. Only then use the same keys and decision with `--apply`. Dry-run writes nothing.
- E3. Bind deployed-edge writes and reads at `src/plangraph/keeper/store_create.py:421`, `src/plangraph/keeper/store_create.py:698`, `src/plangraph/keeper/store_ops.py:140`, `src/plangraph/keeper/store_context.py:491` and `src/plangraph/keeper/store_worker_helpers.py:143`. The reaper changes run through the same scoped graph operation before any authorized named close. Share one eligibility calculation between preview and claim. Import and replay preserve the overlay and its native audit history.
- E4. Project show, ready and snapshot through `src/plangraph/keeper/store_read.py:55`, `src/plangraph/keeper/store_read.py:104` and `src/plangraph/keeper/store_read.py:242`. Expose `plangraph merge-close --undeployed --json` with optional project, host and unit filters. Report known outstanding duties per pair and a distinct item count, with separate hold output. Exclude historical unknowns and no-install work from outstanding. Apply caller scope before filters and counts. PR 2 fills in observed dispositions and switches the oversight beat from its existing source.
- E5. Extend `plangraph keeper-restart --deployment-state --dry-run --close-keys FILE CHECKOUT KEEPER_CONFIG MIGRATION_DSN_FILE` for preview on an authorized copy. The corresponding apply requires the exact protected GO schema declaration. Use the existing runtime/DDL role isolation and backup/restore sequence at `rust/plangraph-cli/src/keeper_restart.rs:39`. The protected no-migration deploy path at `rust/plangraph-cli/src/keeper_deploy.rs:108` must refuse this effective schema rise. Extend the Rust schema reader at `rust/plangraph-cli/src/land/keeper_schema.rs:60` to recognize the native migration on a pinned candidate. Keep Python registry and fold unchanged.

### Copy rehearsal and first close

On an authorized keeper copy, snapshot identical Git pins and graph inputs before and after migration. Report per project counts by lifecycle and deploy disposition, plus distinct known outstanding items and pair counts. After applying the reviewed reaper edge edits in the copy, simulate the held named close policy read-only. List and count per project the exact keys that would newly become done and the exact lanes that become ready because those dependencies close. Count differences against the same graph and eligibility inputs. An explicit deployed edge must stay blocked on done alone. Print the per-key proof or refusal with the pinned input and scoped approved list. The GO request includes both sets of before/after counts, the edge readback, newly closing keys, dependency-ready lanes, and backup/restore evidence. Actual live numbers require an authorized copy.

Verify the backup and a restore in an isolated store. Preserve the existing state and evidence and compare event high-water marks. Before the live schema rise, quiesce mutating traffic until migration and native startup smoke pass. On failure, restore the previous binary, unit and verified backup before reopening traffic. After accepting writes, a restore needs a protected recovery plan. A software rollback must fence fresh claims until the overlay can again be enforced. Keep the hold marker and both timers off during the authorized restart and the copy rehearsal. The shipped native unit can read the preceding schema. A follow-up pull request requires the migrated schema in the Keeper unit after the live migration. Production close starts only when the overseer authorizes the exact key list, after the reviewed deployed reaper requirements have been written and read back. Run the approved named pass and save its report. It does not lift the hold or permit an automatic pass.

## Reuse

Use item-scoped delivery and the Keeper event transaction already used by named close. Reuse the manifest retirement rule at `rust/plangraph-cli/src/deploy_manifest/mod.rs:52` and the existing scan in `rust/plangraph-cli/src/keeper_policy/deploy_snapshot.rs:194`. Export its attributable path result through the existing native snapshot interface rather than calling the private helper across modules. Use the existing hold marker and recorded decision scope. Keep Git and host reads out of the writer lock.

## Tests

- X1. E1, changed. cargo target keeper_merge_refresh::verified_merge_closes_without_live_deploy_proof. Starts the native binary against a held fixture store, runs the exact named route, and asserts the legacy done state, native classification and audit. It checks startup and the unauthorized and unverified key paths.
- X3. E3, changed. cargo target keeper_merge_refresh::deployed_edge_gates_ready_and_claim. Asserts B3's define/edit, claim and cancellation parity, reaper-edge readback and a done dependency leaving the explicit edge blocked.
- X4. E4, changed. Filter `undeployed_view_uses_scoped_obligations` in `keeper_merge_refresh` and `merge_close`. Checks the complete contract inventory, native authentication and scope before filters, distinct counts and exclusion of historical unknown and no-install rows.
- X5. E5, changed. `keeper_storage_schema::deployment_backfill_and_restore_preserve_legacy_rows` checks the unknown-only backfill, legacy reader and restore. `keeper_merge_refresh::verified_merge_closes_without_live_deploy_proof` runs the rehearsal command with exact close and ready deltas and no event writes. `keeper_merge_refresh::deployment_migration_apply_uses_real_psycopg_connection_info` checks the apply command, real connection fields, runtime grants and startup recovery.

| Check | Test file | Marker |
| --- | --- | --- |
| X1 | `rust/plangraph-cli/tests/keeper_merge_refresh/deployment/native/close.rs` | native held close |
| X3 | `rust/plangraph-cli/tests/keeper_merge_refresh/deployment/native.rs` | native graph verbs and YAML round trip |
| X4 | `rust/plangraph-cli/tests/keeper_merge_refresh/deployment/native.rs`, `rust/plangraph-cli/tests/merge_close_support/undeployed.rs` | native contract, transport and query |
| X5 | `rust/plangraph-cli/tests/keeper_storage_schema/deployment.rs`, `rust/plangraph-cli/tests/keeper_merge_refresh/deployment/native/migration.rs` | legacy read, archive restore and protected apply |

The PostgreSQL apply contract runs only when the scratch test DSN is set. The native HTTP contract exercises the preceding schema, then checks deployment route authentication, methods, result and scope on the additive schema.

The held close fixture passes the Keeper source checkout to rehearsal and uses
its synthetic delivery checkout only for merge evidence. The apply fixture
supplies the systemd argument flags even when the flags list is empty. The
native train fixture runs the existing deployment gate with the host scope of
a changed service file in a manifest family. Client tests cover UTF-8 output
under the C locale, read fallback without a matching library, and deployment
edges in offline alerts and digest.

## Non-goals

PR 1 delivers the schema, projection, deployed edges, undeployed list, restart/restore and merge-only close. Leave the scheduled hold in place. Automatic production settlement, historical evidence evaluation, incidents, reopen and oversight beat line 3 belong to PR 2. PLAN-CLAIM-GATE remains separately held for overseer text review.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A held installation closes only the named verified keys covered by its recorded grant. Missing deploy proof does not refuse a verified named merge. | X1 |
| B3 | E3 | Ordinary edges accept both completed states. Explicit deployed edges keep blocking after their targets first become done. | X3 |
| B4 | E4 | A single scoped query filters project, host and unit, and counts distinct outstanding items. | X4 |
| B5 | E5 | Old done rows become deploy unknown only. Rehearsal reports newly closed keys and dependency-ready lanes per project without mutation and restore preserves old data. | X5 |
| I1 | E1 E3 E5 | The GO includes the copy report and reviewed reaper edges. The first live close is exactly the overseer-approved named pass under the held marker. | judged: live copy and close need separate authority / both timers stay held, reaper requirements are verified before named apply, approved keys and results agree / sanitized copy and production reports plus backup and restored startup |
