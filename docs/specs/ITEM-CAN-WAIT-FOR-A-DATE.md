# ITEM-CAN-WAIT-FOR-A-DATE

- plan_source. Supplied item plangraph:ITEM-CAN-WAIT-FOR-A-DATE, priority 8, review tier high. SHA-256 97714805e9cdb1bb740c8ca58fe5c6ff43ed34e20c2c0c3998a5caa4dc4fde5b of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. e3084f465e2a3bdfc2cc2911617dd36884fd32513f567653be12bbc904b7dfe3
- tree SHA-256. 6c32bb4ed8e8dcba00465bee45eebd77ef248cb89f77bd140219e5e0ce02b256
- evidence_after_deploy. After the normal migration approval and rollout, record readback of the five supplied dates and confirm future items are omitted from ready.

## Objective

Keeper excludes items with future UTC start dates from ready and refuses attempts to claim them.

## Decision sources

The supplied item requires an optional UTC date. Accept only a real calendar date in YYYY-MM-DD. Missing on create means immediately eligible, omitted on edit preserves the saved value, explicit null clears it. Equality permits a claim from UTC midnight on the named day. Use Keeper's current clock per eligibility operation.

## State and ownership

Store one optional date per item, in an additive native migration with least-privilege runtime grants. Definition changes, their event payload and the date commit together via existing transactions. Preserve the recorded date on rehome. Normalize and authorize create and edit before storing or clearing it. A date assigned after a claim does not revoke that claim. Every new ordinary claim sees the current date within its commit fence. When migrated storage exists, a read failure refuses eligibility clearly.

## Call paths

Extend `deployment_graph.rs::ready`, `train`, `claim` and `claim_facts` so ready filtering happens before limit and its blocked reason names the date. Check claims in prepare and commit. Project the date in `deployment_graph.rs::show` and print it in `deployment/read.rs::show_text`. Extend existing YAML conversion in `deployment_graph/client.rs::import_record` and `export_record` so round trips preserve it. `feeder/form.rs::ready` already consumes Keeper readiness and `feeder/selection.rs::eligible` selects from its items. Feeder pick and start files are under concurrent change. This slice reads those functions and owns no feeder files.

- E1. Native Keeper create, edit, show, ready and claim plus the ready payload consumed by feeder.

## Reuse

Reuse `deployment_graph/write.rs::normalise`, `insert`, `edit` and `append` to compose the native field with existing graph operations. Use `keeper_deployment_schema.rs::INSTALLS` and `grants` for migration and rollout. Keep authorized SQL and book-keeping in those existing transactions.

## Tests

- X1. E1, changed. cargo target keeper_merge_refresh::deployment::native::deployed_edge_gates_ready_and_claim_through_native_verbs. Asserts B1's observable result. Before the date, the item is absent even at a small ready limit and claim is refused with its UTC date. On the date, and after clearing, it is eligible. A missing field preserves old behavior.

Keep the native fixture migration and startup grant checks enabled, and verify the PostgreSQL-backed assertions actually ran.

## Non-goals

Proposed follow-up ITEM-NOT-BEFORE-PLAN-AND-FEEDER-DISPLAY owns plan-page rendering and surfaced feeder skip detail. The operator applies the five requested production dates after authorized migration and release.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Before the date, the item is absent even at a small ready limit and claim is refused with its UTC date. On the date, and after clearing, it is eligible. A missing field preserves old behavior. | X1 |

Mechanical check runs the exact existing cases listed in the card. Extend the changed cases before implementation and record their failing and passing results.

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
