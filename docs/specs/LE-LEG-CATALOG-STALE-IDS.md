# LE-LEG-CATALOG-STALE-IDS

- plan_source. Supplied item plangraph:LE-LEG-CATALOG-STALE-IDS, priority 8, review tier high. SHA-256 91e6199e09ed5e8d0e3752aaccd7bb79823cd6419a308f6b38af2714890c6ee5 of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. a17152ee4755c561691dfe6aeab785580d61e8ba2080606e5f9ae2248103e828
- tree SHA-256. fbdc4d2b81cd2cd3e88cf2006c41de649c0317ac5dfc1642f3656abfdf5ce3c9
- evidence_after_deploy. The offline audit produces reproducible fixture evidence. Live alert delivery is measured by its successor item.

## Objective

A deterministic catalog check reports enabled gateway legs whose exact reference is absent from a served model list.

## Decision sources

The supplied incident requires exact model IDs. `leg_ref.rs::AdapterCatalog::legs` is the route catalog reader, while `opencode_catalog.rs::unknown_model_check_names_the_leg` checks fixture diagnosis. Scope input to enabled legs routed to the same gateway as the supplied `/v1/models` inventory. Match exact advertised IDs. Use normalized provider and model terms only for replacement suggestions.

## State and ownership

Read a complete JSON catalog response and a caller-supplied observation timestamp for the registered gateway profile. Validate shape, expected provider identity and timestamp before reporting absences. Emit one sorted finding per missing leg with its ID, configured model, observation date and up to three stable suggestions. Rank by base name and family matches, with ties broken by exact served ID. Emit no finding for disabled or other-provider legs. Input errors give a separate diagnostic.

## Call paths

Expose `pg-spawnd host audit-model-catalog --gateway ID --served FILE --observed-at UTC` via `host_tools.rs::execute`. The timestamp is RFC 3339 UTC and the input is the complete JSON response with a data array of objects containing string id fields. Consume read-only fixtures at the production comparison boundary. Keep the comparison usable by a later timer.

- E1. Native catalog audit from fixed synthetic inputs.

## Reuse

Reuse the adapter's catalog parser and active-leg filtering semantics. `leg_ref.rs::resolve_leg` supplies the precedent for bounded hints. A suggestion is advisory until a normal catalog review approves it.

## Tests

- X1. E1, changed. cargo target opencode_catalog::unknown_model_check_names_the_leg. Asserts B1's observable result. An enabled missing leg is named once with the closest served ID. A complete all-served fixture is silent. Disabled legs and another gateway do not raise findings, while an invalid response gives a source error.

## Non-goals

Proposed follow-ups LEG-CATALOG-HOURLY-KEEPER-ALERT, LEG-CATALOG-ROUTE-SKIP-BEFORE-SPAWN and LEG-CATALOG-REVIEW-SERVED-REPLACEMENTS own authenticated inventory collection, routing and the review of catalog edits.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | An enabled missing leg is named once with the closest served ID. A complete all-served fixture is silent. Disabled legs and another gateway do not raise findings, while an invalid response gives a source error. | X1 |

Mechanical check runs the exact existing cases listed in the card. Extend the changed cases before implementation and record their failing and passing results.

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
