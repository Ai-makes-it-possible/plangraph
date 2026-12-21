# WS-OPENCODE-GO-LOGIN-LIVE-SEAT

plan_source: Supplied WS-OPENCODE-GO-LOGIN-LIVE-SEAT digest, with D-7190 retirement reflected in the existing GLM retirement spec.
base commit: 00bd13543
card SHA-256: 524bcbaebe88f6f584f42aeae777c18d553da9016e95dcdb1814efad44acb810
tree SHA-256: 71293b52c0136e13115405d5869301197cf5b5dc0cf36d8092cafa0f0483d437
evidence_after_deploy: Capture redacted configuration readback, actual served-model rows from the named host, the MiMo exact-model and eligible-card evidence, and a verdict from a bare user unit.

## Objective

Verify live OpenCode Go login and supported model service from the workstation, plus MiMo capacity and bare-unit harness resolution on the coding host.

## Decision sources

Read the workstation account's effective provider mapping, the actual managed service listener and the live provider model list. D-7190 disables the GLM 5.3 Flash IDs. The historical digest's GLM requirement is fulfilled only by a currently approved eligible GLM variant or explicitly revised by the owner. Preserve the retirement. The live OmniRoute Xiaomi MiMo provider's model listing is authority for its served model ID. Preserve the checked-in mapping when it matches, and coordinate a registry-owned change when verified evidence differs.

## State and ownership

The workstation owner retains account and unit configuration. Use the same runtime identity as the actual seat and redact login data, endpoint details and service environment. The managed service retains its listener unless the owner selects a port change. A missing model, existing listener collision or unresolved bare-unit binary path keeps the associated live probe open, with a typed reason in the receipt.

## Call paths

E1 covers workstation login, model listing, port resolution and a real served seat receipt. E2 reads the live MiMo model listing, updates the authorized registry/client model mapping if needed, with native registry validation and the generated surfaces recorded by the deployment owner, and verifies one review result and 300k-card eligibility. E3 starts an authorized review through a bare systemd-run user unit and verifies the resolver returns a verdict without inheriting an interactive PATH.

## Reuse

Use the shipped pg-spawnd health probe and its existing host state. Use rust/pg-spawnd/src/gateway_witness.rs for route attribution and the existing registry verification path for model changes. Keep route retirement and reprobe owners intact.

## Tests

| Test | Entry | Case | File | Label | Named test or probe | Expected result |
| --- | --- | --- | --- | --- | --- | --- |
| X1 | E1 | B1 | `docs/spawner-leg-state.md` | changed | `go_models_served` | See probe steps below. |
| X2 | E2 | B2 | `docs/spawner-leg-state.md` | changed | `mimo_listing_review_and_card_eligibility` | See probe steps below. |
| X3 | E3 | B3 | `docs/spawner-leg-state.md` | changed | `bare_user_unit_returns_verdict` | See probe steps below. |

X1, X2 and X3 are named live probes in the mapped operator guide. For each, stage a pre-change observation and the accepted observation with the same host identity. X1 checks a port collision or missing authenticated OpenCode Go listing and then verifies served native Go models. X2 compares live MiMo IDs, the returned review leg and requirement for a 300k card. X3 contrasts a bare unit with unresolved harness and a bare unit returning a verdict.

## Non-goals

Keep retired GLM IDs unavailable. Any managed service modification or credential entry is a host-owner action.

## Acceptance

Validate registry JSON and run the three guide probes with authorized seats. Require exact model/host attribution and a parsed verdict for E2 and E3. Record the owner decision for the GLM branch before marking complete.

```sh
python3 -m json.tool catalog/ai-registry.json >/dev/null && python3 -m json.tool configuration/opencode/providers.json >/dev/null
```

## Open questions

- Q1. Which GLM evidence is valid after D-7190? Options: demonstrate another approved Go GLM model, or amend the done criterion to use a currently eligible Go leg. Default: preserve retirement and hold the GLM clause until the owner confirms an eligible variant or amends it.
- Q2. How should the port collision be cleared? Options: use the existing healthy managed service endpoint, or provision a distinct owner-approved port. Default: reuse the verified managed endpoint.
