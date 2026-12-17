# SETTINGS-EFFECTIVE-PROJECT-LOOP-LIMITS-READBACK

- plan_source: Accepted pipeline plan v1.1, §5 F5, §§7 and 12; MAP2 F5, D-r, KE1 §§4–5, R5 §5 and plan review r8–r9.
- base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (stack on PIPELINE-LEG-CONFORMANCE-MODE and its required MODEL-PROVIDER-ORDER head when unlanded, under D-7251; F1 orders delivery).
- card SHA-256: eb1fe4ad7b3383a35b9ffd2baf151027bb858c6cf0bdc91cbe6d8d835f47c976
- tree SHA-256: 13c11ae319f2162bf54f0f8fd79f7027f7b8b0cdb930eb03fe6395e3e0bf8bb7
- evidence_after_deploy: Attach settings read-back for two synthetic projects before and after a save through the page, with keeper, route and spawner revision parity.

## Objective

Show effective project loop limits in the existing Settings tab and save the project's leg-conformance mode through that tab.

## Decision sources

R5 §5 is confirmed by `rust/pg-spawnd/src/settings_web.rs::rpc`, `rust/pg-spawnd/src/work_mode_settings.rs`, `rust/pg-spawnd/src/round_progress.rs`, `rust/pg-spawnd/src/step_runner.rs` and `catalog/ai-registry.json`. The current endpoint accepts the user-wide work-mode tool. Use registered project+repo binding and M1's `project_dispatch_settings` export for a single authorized project. M2 owns `resolve_plan_conformance` and its values off/warn/enforce. Add a compare-and-set update of that field against the M1 source revision using the M1 settings authority's existing writer. If M1's pushed head exposes only reads, add the authorized write to that same module and source under the write set. The Settings process itself does not confer authority based on a client-supplied project string.

Show review/fix rounds, seats, effort, cost caps and model order as rows with effective value, scope (consumer/mode/role/risk as applicable), source type and revision. Native review ceiling and stall limit come from round progress, batch fixes from the step-runner's accepted limits, seat coverage from the active protected policy, and model order, effective effort and observed cost caps from the same resolver invocation and catalog projection used by route/spawner. Display absent caps and unusable input with explicit status. Do not copy constants or present user preference, requested values or Python-only defaults as native values. The effective row is a production resolver read-back taken against current inputs, scoped to the mode being previewed.

## State and ownership

M1's project settings authority owns durable writes and per-project revision increments. Its compare-and-set rejects stale saves and another project's key. Reload confirms authoritative read-back rather than optimistic success. Refused, dry and concurrent stale writes preserve previous settings. Crash after atomic publication is harmless on retry or read-back. Existing local browser preferences and work-mode store remain independent. Cache no effective row across a source revision.

## Call paths

The existing Settings tab remains. Use a static HTML anchor beside its dynamically rebuilt content and let the existing Rust loopback server render the settings fragment and HTML form. Use the same Host and Origin checks, bounded request body, server-bound project identity and a short-lived form nonce tied to the expected revision. GET and refresh read current policy. POST accepts the one conformance field and redirects to new read-back on success. Use an HTML-only anchor with no JavaScript change. Both inline and route/keeper/spawner readers use M1/M2 production resolution. No vote or launch eligibility rule changes here. Inventory E09 and E18 are read-back probes of existing M2 behavior; M2 owns those enforcement paths.

## Reuse

Keep `settings_web::handle` and its existing page host, the work-mode tool and `page_side.js::renderSettings`. Reuse M1 source authority and M2 setting resolution. Render other loop settings through existing consumer owners, so changing a source changes the next displayed value without another write.

## Tests

- `settings_tab_saves_project_mode_for_all_consumers` loads the served Settings tab, submits its actual form for project A and reads A through keeper, route, spawner and the tab using the new revision. Project B keeps its value. This covers the r8 finding. Fail on malformed or foreign project, cross-origin and stale form, with unchanged durable state.
- `settings_tab_recomputes_each_loop_limit_with_provenance` drives the served Settings view with layered fixtures then changes an effective source. Compare to the real resolver outputs before and after, including distinct modes and a missing cost cap. On main neither the project form nor these rows exist. Preserve existing work-mode tests.

## Non-goals

Editable review or cost limits, a second settings store, an editable policy graph, and pinning runs to new setting revisions.

## Acceptance

Run the card check from the repository root. All named cases must run and pass.

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test settings_web`

The sibling card and tree name the complete write set and test targets. Use synthetic fixtures. A private evidence bundle stays outside the checkout and is supplied by argument. Attach a redacted summary with revisions, counts and outcomes.

Ship with: none (requires M2's effective setting before the UI can ship)
