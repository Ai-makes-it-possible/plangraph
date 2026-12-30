# LE-LEG-CATALOG-STALE-IDS

- plan_source. Supplied item plangraph:LE-LEG-CATALOG-STALE-IDS, priority 8, review tier high. SHA-256 57a1ab46a0f5d47c16eb65eb4c41c628cad5c4f64772b036328ad2a80bf04779 of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. 9f40239053c3148b5be03ad8e9dd602f526d8cfdc8b16f863939e8399d1a2a31
- tree SHA-256. bd031d8699f3421019486672869558eae0165eebb1e4e3fe293795a4003973c9
- evidence_after_deploy. After merged green CI and one review ACCEPT, authorized rollout on the Keeper-side route host records an hourly inventory/check receipt, findings delivery and route skip-only evidence. Changes to served IDs go through ordinary catalog review.

## Objective

Hourly Keeper monitoring flags missing served IDs and routes skip known missing legs before any spawn or run record.

## Decision sources

`leg_ref.rs::AdapterCatalog::legs` currently carries id/model/roles only. `src/plangraph/spawner/cli.py` calls `resolver.py::get_catalog_models` with its default `active_only=False`, so membership in its existing output is insufficient. Add a native active-only catalog projection, preserving the route resolver’s `catalog_row_admitted` and visibility rules from the registered source. Keep the unfiltered lookup for existing reference resolution and fail monitoring as unknown if the authoritative catalog is unavailable. Map a registered gateway profile to configured model prefix `omniroute/`; compare exact configured and served IDs including case. Bind identity to the configured endpoint, trusted local response and observation metadata, with no `owned_by` inference.

Fetched main 43b11372 changes fleet readiness and route evidence, while the active leg catalog and `spawn.rs` route/admission entry points remain. Preserve fleet filtering and placement refusals.

## State and ownership

Use a versioned snapshot for each gateway that records its registered gateway ID, the UTC observation time (`observed_at`), and the complete data from the gateway’s `models` endpoint under API version `v1`, with a nonempty string ID for every model. Use the registered gateway client and existing credential path during authorized rollout; never log secrets. Reject malformed, incomplete, cross-profile and stale responses as unknown, without treating legs as missing. Keep the last verified timed snapshot, usable for two hourly periods, and report collection failure separately. For hints lowercase the final model segment, strip `~` and `-latest`, tokenize on nonalphanumerics, and derive family from the normalized model’s first token and matching provider/family segment. Rank exact normalized basename then full token containment within a matching family, stable exact ID as tiebreaker, max three. Suggestions never affect exact matching.

## Call paths

Expose `pg-spawnd host audit-model-catalog --state PATH --gateway ID --served FILE --observed-at UTC`; `state.rs::resolve_state` supplies AdapterCatalog’s root. A registered hourly Keeper-side service refreshes the inventory, records one deduplicated alert per missing enabled leg, and publishes the verified date. Apply shared model checks to the already ordered route before all `spawn.rs` branches, including placement checkout/Native and review selection, and to route-only reporting. Remove only confirmed missing legs and emit `not_served_on_host` with catalog date; no run row, reservation or child. If all legs are known missing, expose the skip-only result. A normal reviewed catalog PR owns any proposed replacement.

- E1. Native audit command, gateway fixture and hourly Keeper findings writer.
- E2. Normal route and launch entry points consuming the verified snapshot.

## Reuse

Reuse the AdapterCatalog transport with a separate active projection and site-bound endpoint resolution. Use existing `route_skip` formatting without later host-refusal run creation. Reuse the oversight signals publisher and protected systemd deployment inventory. `resolve_leg` edit-distance hints are separate from model-family suggestions.

## Tests

- X1. E1, changed. cargo target opencode_catalog::unknown_model_check_names_the_leg. Asserts B1's observable result. Invoke the actual pg-spawnd binary with --state and recording PG_SPAWND_ADAPTER on a temp state root. A synthetic list lacking `omniroute/deepseek-flash` suggests `kc/~deepseek/deepseek-flash-latest`. All-served is silent, disabled/other profile gives no alert, malformed/failing input is unknown.
- X2. E2, changed. cargo target pg-spawnd::launch::tests::review_route_mimo_not_served_on_host_advances_to_next_seat. Asserts B2's observable result. Keep the existing after-launch refusal case, and add fixture snapshot case demonstrating pre-spawn skip, date, next leg, no run record or booking for skipped leg, and all-missing outcome.

Use the card command in the implementation checkout. Record the selected test count, red on the base, and green on the implementation. Offline fixtures use synthetic inputs.

## Non-goals

The monitor does not edit the catalog. Authentication and live deployment remain with the operator.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | One hourly alert identifies the missing leg and nearest served IDs, and the all-served check is silent. | X1 |
| B2 | E2 | The route skips known missing legs before spawning or allocating a run, recording the catalog date. | X2 |

## Dispatch prerequisites

- Held at dispatch false

## Open questions

Pin the physical catalog reader, gateway profile and hourly service owner from authorized inputs. If active projection requires replacing the current adapter dispatch, use one Rust delegation with deletion of replaced Python. If the authoritative catalog or service configuration is outside this repository, pin its reviewed scope before release. No credential or host identity belongs in the packet.
