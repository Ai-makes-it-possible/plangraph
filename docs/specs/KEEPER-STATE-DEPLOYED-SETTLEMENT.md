# KEEPER-STATE-DEPLOYED-SETTLEMENT

- plan_source. pipeline-plan-1112 and D-7457, revised by pipeline-plan-1116. Source identity SHA-256 289a0bb016fd96e0acd13090fcae77456032c5c2e715056648859fece0257c6c.
- base commit. b1c4eeed2d161168bef9beb39fb09daee0485c49
- card SHA-256. c1a8b04f3f0b62128f58a6fe4b10000387fe040b19990f6ad69196d1d8b67276
- tree SHA-256. d77413fcaef68989781c3fb1923644e91f06bdf38383f9541ce6b5f592af8ba3
- evidence_after_deploy. Retain the PR 1 baseline, authenticated host-readback and backfill evidence, one deduplicated unit incident, and the live oversight line.

## Objective

Settle production deployment from verified host receipts, backfill eligible historical proof, and record failures and authorized reopen. This is PR 2 of [KEEPER-STATE-DEPLOYED](KEEPER-STATE-DEPLOYED.md), with its own implementation scope and checks. Both slices belong to the same Keeper item.

## Decision sources

- D1. D-7457 and pipeline-plan-1116 govern settlement. PR 1 must have landed and passed the migration, restore, reaper-edge and first named-close checks. Its old done rows start deploy unknown. Land the independent verified hold reader from LE-CLOSE-MERGED-NO-PATH-FOR-UNIT-HELD-OFF-BY-DECISION before wiring PR 2. An automatic pass requires the operator's existing authorization to lift the scheduled hold. PR 2 never grants an install or a feeder hold lift.
- D2. Confirm installation when the installed revision contains the item's landing, as an ancestor or the same revision. A newer descendant satisfies the same landing. An unreadable or unverified revision cannot prove removal. A newly verified older or divergent installed revision only invalidates settlements whose landing it no longer contains.
- D3. Pipeline-plan-1116 accepted the hold and retry decisions. An all-held item remains done with recorded holds and zero outstanding duties. Mixed coverage requires positive proof of all unheld duties and any independent Live obligation. An authorized router can retry the same landing after clean readback and recorded approval. A later unit failure is one incident for the unit, host and activation, and preserves existing deployed states. Only confirmed installed ancestry loss or withdrawal of a hold used in settlement moves deployed back to done.

## State and ownership

Use the PR 1 native projection and audit relation, stored done compatibility, epoch and close binding. Observe the same protected active manifest, registry and exact per-item landing duties. Keep a durable reconciliation cursor separate from close progress and retain per-repository incompleteness. Warm host and Git facts outside the write transaction. Recheck the item, epoch, close event sequence, held pair authorization and observed binding in the transaction. On retry, identical current inputs produce no duplicate events. Keep the latest confirmed proof during timeouts and malformed or unavailable reads and mark coverage stale. Preserve the actual hold and retirement history without counting either as install proof.

| From | To | Trigger | Evidence | Who may apply | Refusal or unchanged result | Event |
| --- | --- | --- | --- | --- | --- | --- |
| done | done | Historical evidence evaluation or hold classification | Bound proof is incomplete, or protected pair-specific hold is valid | Keeper settlement | Unknown historical proof stays outside outstanding. Held-only has no overdue duty | Native `deployment_classified` or `deployment_hold_recorded` on change |
| done | deployed | Reconcile approved rollout or backfill | Every required nonheld pair has current installation proof and Live where required. At least one real positive witness | Keeper settlement | No positive proof, all pairs held, or incomplete history/readback | Native `item_deployed` |
| done or deployed | same state | First verified failure of unit on host in this activation | Current failed unit observation tied to host and activation | Keeper settlement, or verified scoped report | Repeat observation, older binding and unavailable read do not produce another incident. New settlement still needs successful proof | One native unit incident |
| deployed | done | Verified installed revision ceases to include a required landing, or protected hold used in settlement is withdrawn | Current installation ancestry or a confirmed change in decision scope | Keeper settlement | Unit/Live failure alone keeps deployed. Unknown read or an unrelated withdrawal does not demote | Native `deployment_invalidated` |
| done or deployed | open | Router reopens a verified failed rollout | Current linked incident, recorded decision and reason | Scoped router | Cancelled/locked state, stale epoch, wrong scope or absent proof | Native `deployment_reopened` and legacy-compatible reset events |
| open | done | New verified delivery, or explicitly authorized same-landing retry after clean readback | PR 1 merge proof plus any required retry approval and verified clean binding | Named router or approved scheduled policy for new delivery | Original failed landing cannot be silently closed again | Existing merge-close events and native classification |

Store one durable canonical incident keyed by normalized unit, enrolled host and activation identity. The observation evidence living with that incident identifies the release and time. Link all currently affected item/epoch/landing bindings to the same incident. Do not append a fresh audit incident to each item's history. If additional affected items are discovered later, add only links. Viewing an affected item resolves the same incident while respecting caller scope. Legacy `incident_appended` behavior for unrelated incident verbs stays unchanged. A verified pre-settlement failure can mark the duty failed and block deployment. A later failure remains visible without invalidating deployed or blocking a deployed edge for that already-settled item. Unavailable observations are coverage issues. A failed independent Live observation blocks first settlement and remains visible as a diagnostic after settlement, without masquerading as a unit incident or proof of ancestry loss.

A withdrawn hold invalidates the projection if that hold was used in settlement. Clear the exception and restore the obligation. A subsequent settlement must verify actual installation and required Live proof. Mere lack of a fresh decision read is not withdrawal. The authorized reopen clears claim, delegate, lease, review and current deployment binding on a new epoch while preserving historical proof. Use the existing legacy-compatible reset sequence and the native reopen event. Pin the failed landing as a watermark against old receipt or close retries. An explicit router retry requires clean current readback covering the exact old landing set and a recorded approval. The scheduler cannot retry that failed binding on its own.

## Call paths

- E2. Reconcile indexed done and watched deployed bindings from authenticated host-sync observations through `rust/plangraph-cli/src/keeper_policy/refresh_preview/release.rs:20` and the scheduled entry at `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs:136`. ITEMS-CLOSE-BY-THEMSELVES-AFTER-HOST-SYNC supplies readbacks. Wire the already-landed `keeper_policy::deploy_hold` reader into settlement here. Feed it the pinned protected decisions and manifest facts, bind its record to the current item, epoch and landing set, and recheck the decision revision under the transaction. SETTLEMENT alone writes `deployment_hold_recorded` and withdrawal invalidation events, and reports the applicable hold and authority through the deployment projection and `rust/plangraph-cli/src/merge_close/deploy_scan.rs:152`. A local owner hold stays a separate display fact. Use ancestry per item and host, registered roles and current activation/stamp. Unit state, timer or oneshot semantics and environment readiness are first-settlement duties. Keep current readback and failure identities available even when a release activation or a Live witness fails. Backfill from old verified evidence only when the current epoch, owned landing and required deployment obligations can all be proven. No proof means deploy unknown, not overdue. Run the same settlement against a pinned authorized copy before production and report per-project eligible, deployed, unknown, held, pending and failed counts against the PR 1 baseline.
- E6. Bind deployment incidents and explicit reopen through `src/plangraph/keeper/store_cards.py:34` and `src/plangraph/keeper/store_reopen.py:31` using the native transaction. Keep legacy review reopen and terminal cancel behavior. Store the incident/link and hard invalidation with their respective binding checks. Update `skills/plangraph-oversight/SKILL.md:40` to use the Keeper undeployed list from PR 1 for beat line 3, reporting distinct items and project/host/unit duties with age, and naming holds separately. The displayed incident can be shared by many keys.

## Reuse

Use receipt deduplication at `rust/plangraph-cli/src/keeper_policy/refresh_preview/release.rs:189`, the active roles at `rust/plangraph-cli/src/deploy_manifest/mod.rs:383`, and the existing merge-scope cursor. Preserve owner-hold display through `rust/plangraph-cli/src/merge_close/deploy_scan.rs:152`. Only verified protected decisions supply settlement holds. Use PR 1's scope and projection to expose events without modifying the frozen Python fold.

## Tests

- X2. E2, changed. cargo target keeper_host_sync_evidence::deployment_requires_current_receipts_for_owned_targets. Asserts B2's exact and descendant revisions, partial host coverage, tracked activation, positive proof versus all-held, the protected hold event and withdrawal versus an unavailable read and local owner hold, per-item tranche attribution, and complete versus insufficient historical evidence.
- X6. E6, changed. cargo target keeper_merge_refresh::failed_rollout_incident_and_reopen_are_epoch_bound. Asserts B6's multi-item unit incident deduplication across retries, preserved deployed states and edges after failure, demotion only for confirmed ancestry loss or hold withdrawal, and authorized reopen with replay protection.

| Check | Test file | Marker |
| --- | --- | --- |
| X2 | `rust/plangraph-cli/tests/keeper_host_sync_evidence.rs` | changed check, new Rust test |
| X6 | `rust/plangraph-cli/tests/keeper_merge_refresh.rs` | changed check, new Rust test |

## Non-goals

Do not change merge review, queue authority, claim spec policy or the PR 1 named-pass requirement. Scheduled execution follows a separate operator release of the held marker.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B2 | E2 | Complete evidence on exact or descendant revisions settles deployed. All-held and unknown historical rows stay done, and receipts are idempotent. | X2 |
| B6 | E6 | A shared unit failure creates one incident per unit, host and activation. Existing deployed state survives failures without revision loss or hold withdrawal. A scoped router can reopen and authorize a clean same-landing retry. | X6 |
| I2 | E2 E6 | The copy compares eligible evidence counts with PR 1, and ordinary host readbacks settle approved deployments while oversight reports the same debt. | judged: verified receipts and staged production authority required / deployed and debt counts agree with current bindings, and one test failure yields a shared incident / copy report, activation and settlement events, oversight line |
