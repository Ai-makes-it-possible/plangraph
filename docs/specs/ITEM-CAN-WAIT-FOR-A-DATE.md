# ITEM-CAN-WAIT-FOR-A-DATE

- plan_source. Supplied item plangraph:ITEM-CAN-WAIT-FOR-A-DATE, priority 8, review tier high. SHA-256 c4152fb4ce32f4699f0ecc52284b5dabd21b6c11e775cac0fd0a227980726213 of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. 8f65a9b75db1690af6cf5b87e09145d5b33ad0d1e716bd39605b83b9df826865
- tree SHA-256. e922162346163011131b84527da1553ba77dd6cdbd81d3834664a62d76fc5cf4
- evidence_after_deploy. After merged green CI and authorized schema rollout, the Keeper owner edits the five supplied Server items with their recorded dates and retains readbacks and ready exclusions for dates still in the future. Fixture proof includes all boundaries independently of rollout date.

## Objective

An optional UTC start date gates Keeper readiness, claims and feeder starts, and appears in show, snapshots and the plan page.

## Decision sources

`deployment_graph.rs` owns readiness and claim-facts overlays, `deployment_graph/client.rs` owns local and YAML projection, and `deployment/read.rs::name_fields` extends snapshot field names. `ui/src/data/plan.ts` decodes the plan and `ui/src/pages/ItemDetails.tsx` renders date facts.

Fetched main 43b11372 adds daemon pick-card and feeder pick receipts and changes the deployment fixture. Apply the gate before those receipts and preserve the new spawner claim protections.

## State and ownership

Use nullable PostgreSQL DATE `items.not_before`, with a canonical `YYYY-MM-DD` string on the wire, null to clear, omission to retain on edit, and invalid date refused before mutation. Take one UTC date per operation, inclusive at UTC midnight. Native migration v32 advances LATEST and INSTALLS with grants as needed. Keep INSTALL as the deliberately v30 fixture constant and explicitly apply both fixture migrations where the date is tested. Gate date helpers on a separate column-presence probe and refuse an explicit date write on an unmigrated schema. Existing absent-date callers retain legacy behavior. Create inherits create authorization; open edit inherits existing edit permissions; claimed/in_review date changes are router-only under the existing active-edit epoch fence. Terminal states follow existing edit rules.

## Call paths

Add `not_before` to the deployment bridge’s create/edit/apply_ops handling, `claim_facts`, ready and blocked. Keep blocked’s dependency-key map compatible; expose date holds in separate `not_before_holds` on the native ready/context payload and in the CLI blocked rendering as `not_before=YYYY-MM-DD`, alongside any deployment/dependency reasons. Claim refusal names the date before any start write. Step through local and cached snapshot projections using ADDED/name_fields, and YAML `import_record`, `export_rows` via `_read_items`, and `export_record`. Print the date before the no-deployment early return in `show_text`. `feeder/selection.rs` excludes held keys and records skip reason plus date even when ready already omitted them, using `runtime/reads.rs` and the existing exclusion pipeline. Feed a typed optional field to the existing plan details facts row, using the canonical UTC string.

- E1. Keeper native create/edit, ready/blocked, claim, show, YAML and snapshots.
- E2. Feeder selection and exclusion output.
- E3. Plan page item facts.

## Reuse

Use existing date parsing, same-transaction edit hooks, snapshot field filters, active-edit guard, and feeder exclusions. Review r1 5: rejected the proposed change to the v30-only INSTALL constant. `keeper_deployment_schema.rs::INSTALL` explicitly serves v30 callers; the v32 test supplies its own SQL and asserts the new probe.

## Tests

- X1. E1, changed. cargo target keeper_merge_refresh::deployment::native::deployed_edge_gates_ready_and_claim_through_native_verbs. Asserts B1's observable result. Use an isolated migrated PostgreSQL fixture and injected UTC date. Extend deployed_edge_gates_ready_and_claim_yaml_roundtrip as an additional exact selector alongside the HTTP fixture. Cover before/equal/after, null/absent/invalid, actor and epoch fences, combined blockers, show for open rows, field-filtered snapshots, YAML round trip and missing v32.
- X2. E2, changed. cargo target feeder_dry_decision::picks::date_holds_explain_feeder_exclusions. Asserts B2's observable result. Drive production preparation with a ready payload and date-held row; assert no pick and the date in output, then eligible on the date.

Use the card command in the implementation checkout. Record the selected test count, red on the base, and green on the implementation. Offline fixtures use synthetic inputs.

## Non-goals

The date never authorizes the underlying action or starts it automatically. No live item edits in the spec round.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Future date refuses and is visible across Keeper read surfaces, and equal date or cleared field permits normal progress. | X1 |
| B2 | E2 | Feeder skips and names the future date; eligible on the date. | X2 |
| B3 | E3 | An open item shows the UTC date in the rendered plan details. | judged: existing frontend surface / date visible for open item and absent for unset item / rendered fixture evidence |

## Dispatch prerequisites

- Held at dispatch true

## Open questions

Release the hold when the orchestrator resolves presentation under the Rust-only rule. Options are approval for a presentation-only change to the existing plan decoder and details component, or an approved Rust-rendered path to the same page. Default hold. The current UI has no generic field renderer for this date. The Keeper owner verifies the contract’s first-use dates before editing. Apply 2026-12-29 to the shadow-week item, 2026-12-27 to the ClamAV item, 2027-01-06 to the lease-DNS item, and 2027-01-22 to both delayed deletion items. Resolve the exact keys from the supplied Keeper contract.
