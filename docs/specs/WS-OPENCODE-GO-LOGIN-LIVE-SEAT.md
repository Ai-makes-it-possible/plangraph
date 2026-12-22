# WS-OPENCODE-GO-LOGIN-LIVE-SEAT

plan_source: Supplied WS-OPENCODE-GO-LOGIN-LIVE-SEAT digest, with D-7190 retirement reflected in the existing GLM retirement spec.
base commit: 00bd13543
card SHA-256: 5887f55af4ccc1551117069e007f1096284270b050c693926c4931b12ad4ed1b
tree SHA-256: 71293b52c0136e13115405d5869301197cf5b5dc0cf36d8092cafa0f0483d437
evidence_after_deploy: Capture redacted configuration readback, actual served-model rows from the named host, the MiMo exact-model and eligible-card evidence, and a verdict from a bare user unit.

## Objective

Verify live OpenCode Go login and supported model service from the workstation, plus MiMo capacity and bare-unit harness resolution on the coding host.

## Decision sources

Read the workstation account's effective provider mapping, the actual managed service listener and the live provider model list. D-7190 disables the GLM 5.3 Flash IDs. The GLM retirement spec is a hard prerequisite for E2. Wait for its readback and reuse its one authoritative registry-omniroute renderer before regenerating overlapping catalog, provider and gateway surfaces. Read the [retirement spec](GLM-5-3-FLASH%2DRETIRED%2DFROM-ALL-ROUTES.md) and preserve its catalog tombstone, inactive provider rows and no-active-alias invariant. If retirement is pending, keep E2 read-only. The historical digest's GLM requirement is fulfilled only by a currently approved eligible GLM variant or explicitly revised by the owner. Preserve the retirement. The live OmniRoute Xiaomi MiMo provider's model listing is authority for its served model ID. Preserve the checked-in mapping when it matches, and coordinate a registry-owned change when verified evidence differs.

## State and ownership

The workstation owner retains account and unit configuration. Use the same runtime identity as the actual seat and redact login data, endpoint details and service environment. The managed service retains its listener unless the owner selects a port change. A missing model, existing listener collision or unresolved bare-unit binary path keeps the associated live probe open, with a typed reason in the receipt.

## Call paths

E1 covers workstation login, model listing, port resolution and a real served seat receipt. E2 reads the live MiMo model listing, updates the authorized registry/client model mapping if needed after the retirement prerequisite, uses the same registry renderer and requires a rendered and live negative control for the retired IDs, and verifies one review result and 300k-card eligibility. E3 starts an authorized review through a bare systemd-run user unit and verifies the resolver returns a verdict without inheriting an interactive PATH.

## Reuse

Use the shipped pg-spawnd health probe and its existing host state. Use rust/pg-spawnd/src/gateway_witness.rs for route attribution and the existing registry verification path for model changes. Use rust/pg-spawnd/src/health_cli.rs::execute for the installed probe. A change to the MiMo mapping runs the retired-ID regression and compares live and generated lists before publication.

## Tests

| Test | Entry | Case | File | Label | Named test or probe | Expected result |
| --- | --- | --- | --- | --- | --- | --- |
| X1 | E1 | B1 | `docs/spawner-leg-state.md` | changed | `go_models_served` | Verify authenticated discovery, a functioning managed service and served DeepSeek plus the owner-approved eligible model. Bind both models to current workstation run receipts. |
| X2 | E2 | B2 | `docs/spawner-leg-state.md` | changed | `mimo_listing_review_and_card_eligibility` | Match the upstream model ID, configured alias and observed review model, receive a parsed verdict, and admit the same reviewed model for a card requiring 300000 input tokens. Require zero active retired aliases across the retired surfaces. |
| X3 | E3 | B3 | `docs/spawner-leg-state.md` | changed | `bare_user_unit_returns_verdict` | A bare systemd user unit with no inherited interactive PATH resolves the intended executable and returns a parsed verdict tied to the live invocation. |

Add each probe as a level-three heading in the existing guide, with the owning host role and its redacted readback. Record the initial listener or login failure separately from the accepted X1 receipt, verify the model approval and retain the live verdict for X2 and X3. Require the X3 unit and verdict run IDs to match.

## Non-goals

Keep retired GLM IDs unavailable. Any managed service modification or credential entry is a host-owner action.

## Acceptance

Require the three named sections in the existing guide and an operator-supplied version 1 LEG_PROOF receipt. The receipt records X1 discovery, a healthy listener, exact served model and both run IDs with an approval reference, X2 exact upstream and served model, an actual verdict, 300k eligibility and retirement readback, and X3 a matching unit/verdict run ID and verified harness resolution without interactive PATH. An absent receipt, missing probe section or negative evidence fails the card check. Keep evidence in the private operator state.

```sh
test -s "$LEG_PROOF" && for p in go_models_served mimo_listing_review_and_card_eligibility bare_user_unit_returns_verdict; do rg -q "^### $p$" docs/spawner-leg-state.md || exit 1; done && jq -e 'def id: type == "string" and length > 0; .version == 1 and .x1.discovery == true and .x1.listener_ok == true and (.x1.deepseek_run|id) and (.x1.approved_run|id) and (.x1.approval|id) and .x1.served_exact == true and (.x2.provider_model|id) and .x2.provider_model == .x2.served_model and (.x2.review_run|id) and .x2.verdict == true and (.x2.eligible_input | type) == "number" and .x2.eligible_input >= 300000 and .x2.retirement_verified == true and .x2.active_retired_aliases == 0 and .x3.bare_unit == true and .x3.harness_resolved == true and (.x3.unit_run|id) and .x3.unit_run == .x3.verdict_run and .x3.verdict == true' "$LEG_PROOF" >/dev/null
```

## Open questions

- Q1. Which GLM evidence is valid after D-7190? Options: demonstrate another approved Go GLM model, or amend the done criterion to use a currently eligible Go leg. Default: preserve retirement and hold the GLM clause until the owner confirms an eligible variant or amends it.
- Q2. How should the port collision be cleared? Options: use the existing healthy managed service endpoint, or provision a distinct owner-approved port. Default: reuse the verified managed endpoint.
