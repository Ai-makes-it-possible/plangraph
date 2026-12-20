# Refresh host model discovery and check candidates before routing

plan_source: Keeper digest for plangraph:LE-CATALOG-LAGS-THE-LIVE-MODEL-LISTS, with D-2038 and router/DECISIONS.md rules 3.97 and 3.98
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 0e1cb9ce6230bc167d06f548bef9f0e44365a2bb7f35e69ca0c8ea907a78f35b
tree SHA-256: d695e776a2c461f63be81c1752182dff59019bd7205e8eeca04509ef27f68efa
evidence_after_deploy: Record fresh scans from all configured hosts, the normalized diff and exact-id review admission for live models, including a covered free fallback after a paid stop.

## Objective

Keep a per-host review catalog current with the live OpenCode, agy and OmniRoute lists and verified serving status.

## Decision sources

- Treat the owner report of missing Muse Ember and SubQ ids as a dated incident. Resolve exact provider-qualified names offered by current host listings. The base already declares the two OpenCode Go free identities at `src/plangraph/planner/legs.py:229` and `src/plangraph/planner/legs.py:238`. A guessed suffix or an alias cannot prove a served identity. Record both the provider's exact name and the catalog leg id. Never derive effort from a successful response if the harness did not serve that effort.
- D-2038 and the routing-registry skill give `catalog/ai-registry.json` authority for provider definitions, tier, canonical family, context, cost entitlement, role and tool contracts. Rule 3.98 approves registry sync and rule 3.97 requires it across hosts. The scheduled runtime view overlays observed availability. A newly discovered model with an unambiguous mapping under a declared, reviewed provider policy starts disabled pending a canary. Require known family, tier and context plus existing tool eligibility before considering it for a verdict seat. Retain unmapped discoveries as pending catalog records for oversight instead of inferring those fields from names or quota behavior.
- Scope probes by configured host and provider/account availability. Existing entitlements and quota rules precede a probe. Use the established exact-response tiny canary (`src/plangraph/spawner/leg_probe.py::probe`, `::probe_served_legs`). Listing discovers names and a valid canary enables the eligible local candidate. Keep health, quota/pool exhaustion, authentication and benchmark availability distinct. Current free legs remain candidates when an admitted paid pool reports a verified stop. Preserve declared bans, disabled models, family exclusions and tier order.

## State and ownership

One scheduled Rust process per configured host owns a versioned private observation generation, with source policy identity, host, timestamp, each successful provider listing boundary and last exact canary outcome. Reuse host identity, file locking, atomic private writes and the availability ledger. Build the next generation away from current readers and replace it only after validation. On timeout, incomplete pagination, bad parse or authorization failure, keep last confirmed inventory with an unknown/unfresh marker for that source. A complete authoritative inventory missing a previously listed identity changes that host's state to absent immediately and records a tombstone. Confirming a reappearance puts it through the canary again. Never infer fleet absence from one host. Bound list and canary time, size and concurrency, and publish probe cost/count and due time. A crash leaves the old generation available with an age, never a partial decision. Redact provider diagnostics before journal or digest.

## Call paths

1. Install the manifest-managed timer on each configured host. `plangraph catalog reconcile --once` reads that host's OpenCode listing using the existing standalone surface (`src/plangraph/routing_support/resolver.py::_probe_served_models`), agy's authenticated model list and OmniRoute's existing read-only listing surface. Use the harness CLI or gateway adapter as installed, with structured normalized output. A host without a configured client says unavailable. Never invoke a mutating gateway endpoint. Keep actual list and tiny-probe adapter arguments from the existing clients and source registry. Move reusable reconciliation/probe projection to Rust with one invocation and deletions if the Python boundary is changed.
2. The Rust catalog snapshot command returns one generation's routable legs and observed status. `src/plangraph/planner/routing.py::plan_spawn` takes it once before binding review candidates. Extend the explicit leg lookup used by spawn and `rust/pg-spawnd/src/leg_ref.rs` to use the same typed leg set, including canonical allocation identity. Existing fixed review priority keeps its order, then policy-eligible discovered legs enter their declared tier in stable provider/identity order. A host-placement decision reads eligibility for the destination, never promotes another host's discovery as its own. Preserve the launch-time canary fallback when a snapshot expires and propagate updated auth/quota refusal. Review still requires any separate benchmark, writer-family or repository tool conditions.
3. Oversight consumes the current diff and age once per scan. Include host, generation, added, enabled, disappeared, returned, unknown and blocked counts, plus changed exact ids and machine-readable reasons. Integrate the normal alert/recovery behaviour for an overdue or repeatedly failed listing. Emit fixed summary fields with sanitized reason codes.

## Reuse

Reuse host readiness's per-host served-leg evidence (`src/plangraph/spawner/host_ready_source.py::settle_served_legs`), actual tiny-canary protocol, configured registry, exact OpenCode provider overlay, current route/exclusion policy and existing deployment manifest. Read-only observation supplies routing eligibility without rewriting canonical registry source, generated combos or client configuration. Where Python compatibility code is replaced, keep one Rust invocation at each necessary boundary under D-7207.

## Tests

- `catalog_reconcile_adds_probes_enables_and_marks_disappeared_models` drives the CLI with fake complete listings for all three providers and the real reconciliation state machine. Verify exact-id distinctions, pending unknown family and enabled approved candidate, tombstone, reappearance probe and idempotent repeat.
- `partial_listing_and_auth_failure_preserve_known_inventory_with_unknown_status` drives the production CLI path with malformed or truncated listings, a time-bounded probe and changed policy identity. Assert no false tombstone, no authorization bypass and a stable last good generation after failed publication.
- `review_route_and_pinned_dispatch_use_fresh_host_catalog` reaches the real planning and placement paths with different host snapshots. A reviewed dynamic leg routes and executes only where probed. A paid quota stop allows the existing free candidate under the same family/role controls. Disabled, absent, wrong effort and unknown identity cases do not acquire a slot.
- `oversight_reports_catalog_diff_and_recovers_after_fresh_scan` verifies exact changes and stale state through the digest reader without raw provider output.

## Non-goals

Automatically authoring shared registry policy, gateway mutations, benchmark acquisition, generating aliases from user wording and new account setup are outside this job.

## Acceptance

Run the card command. After an authorized deployment, verify one scheduled generation on each configured host. Confirm a successful lookup of the currently served Muse Ember and SubQ family variants by exact identity where present. Show the paid-stop/free-fallback case using the recorded quota fixture or an observed real stop. Record the deployed oversight diff with all host results and readable reasons for genuinely unavailable sources.
