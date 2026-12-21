# CATEGORY-WEB-SAVE

plan_source. Supplied keeper digest for `plangraph:CATEGORY-WEB-SAVE` in batch sb19-1102.
base commit. `00bd13543`.
card SHA-256. `034bcf98df210b21c2f87fa5c16feda1579ed1d162b4d1ff3df9e8997d4d8c47`.
tree SHA-256. `45dcc004a82417ea63d71b32df74d25dbc7670f8826a459a661e3f8fee8cdbd9`.
evidence_after_deploy. For browser write, retain authorization, audit event and reload readback. For waiver, retain its D-id and a deployed read-only page check.

## Objective

Resolve the operator-authorized category reorder path and verify its chosen browser behavior.

## Decision sources

D-6826 explicitly requires a router-session D-id. CATEGORY-WEB-TABLE is read-only and CATEGORY-RANK-CORE owns the single category order transaction. The broad ITEM-CATEGORY-RANKED design includes browser persistence. This slice requires the operator decision before any auth or browser write changes.

## State and ownership

If authorized, use the existing authenticated operator session and a short-lived grant scoped to router category-order writes. Keep the grant out of static assets, URLs and diagnostic output. Validate role, project, expected catalog revision and exact permutation at the rank transaction. Record actor, project, request and committed revision via the existing audit path. Reload the snapshot after success. On conflict, show the fresh order and keep the saved order authoritative. If waived, retain the read-only display and omit reorder controls.

## Call paths

Use the Rust category table from CATEGORY-WEB-TABLE and the native rank verb from CATEGORY-RANK-CORE. A drag and equivalent keyboard move submit one order intent through the chosen authenticated page write route. The old client and keeper route proposals refer to `src/plangraph/web/page_table_view.js:1` and `src/plangraph/keeper/api_routes.py:1`; the Rust panel and native service supersede them under D-7207.

## Reuse

Reuse the core authorization, reorder transaction and catalog revision, and installed router principal. The native policy entry in `rust/plangraph-cli/src/keeper_policy.rs::run` is a reference for CLI contract placement.

## Tests

| ID | Test | File | Status | Entry point and expected result |
| --- | --- | --- | --- | --- |
| E1 | `category_reorder_persists_after_router_drag_and_reload` | `rust/pg-category-table/tests/category_reorder_browser.rs` | new | Authorized option only. Drag and keyboard interactions persist and reload the new list, while non-router use is refused. |
| B1 | `category_reorder_api_checks_role_project_and_revision` | `rust/plangraph-cli/tests/category_reorder_api.rs` | new | Authorized option only. Drive the existing rank operation with valid, expired and unauthorized contexts and a stale catalog. |
| X1 | `category_reorder_waiver_keeps_table_read_only` | `rust/pg-category-table/tests/category_reorder_browser.rs` | new | Waiver option only. Inspect the published category panel and find no reorder control or write attempt. |

## Non-goals

Keep authentication changes gated on the operator's approved design and use the core category mutation.

## Acceptance

Run from the checkout root.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p pg-category-table --test category_reorder_browser && \
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test category_reorder_api
```

Record the D-id, then make the card and tree specific to the chosen branch. For browser writes, include the actual issuer, route and deploy files in that revision. For a waiver, remove the conditional API target from the card, quote the waiver and prove the read-only browser behavior.

## Open questions

- Q1. Should the page write category rank? Options are an authorized browser write with short-lived router grant and audited native transaction, or an explicit CLI-only waiver. Default is request a CLI-only waiver and keep the table read-only while the decision is pending.
- Q2. If browser writes are authorized, which approved service owns grant issuance and the page origin? Options are the existing authenticated operator gateway, or a separately approved native route deployed with Keeper. Default is reuse the existing gateway after the operator approves its exact route and configuration files.
