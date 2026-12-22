# CATEGORY-WEB-SAVE

- plan_source. Supplied keeper digest for `plangraph:CATEGORY-WEB-SAVE` in batch sb19-1102. SHA-256 of the reviewed input 73420b40f3e4251a4f7959615be8b2828b6487e08e21be7b89d320fb54367bea
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 780a19eed701e0c647d01d994a7f05d67f769840926d5ce427bb2b8f9a3ee614
- tree SHA-256. 494bb51952a38a8b2d2d4ab49e32f38bb0b8a44a1ed30a2cf68fcfb376ae9377
- evidence_after_deploy. For browser write, retain authorization, audit event and reload readback. For waiver, retain its D-id and a deployed read-only page check.

## Objective

Resolve the operator-authorized category reorder path and verify its chosen browser behavior.

## Decision sources

**Claim status: UNCLAIMABLE.** CATEGORY-WEB-TABLE and router browser-save or waiver decision required. The card stays out of READY until the owner lands the prerequisites and the packet is amended.

D-6826 explicitly requires a router-session D-id. CATEGORY-WEB-TABLE is read-only and CATEGORY-RANK-CORE owns the single category order transaction. The broad ITEM-CATEGORY-RANKED design includes browser persistence. This slice requires the operator decision before any auth or browser write changes. CATEGORY-WEB-TABLE must land first and owns creation of the browser module.

## State and ownership

If authorized, use the existing authenticated operator session and a short-lived grant scoped to router category-order writes. Keep the grant out of static assets, URLs and diagnostic output. Validate role, project, expected catalog revision and exact permutation at the rank transaction. Record actor, project, request and committed revision via the existing audit path. Reload the snapshot after success. On conflict, show the fresh order and keep the saved order authoritative. If waived, retain the read-only display and omit reorder controls.

## Call paths

The authorized branch changes the existing `rust/item-category-web/src/browser.rs` from CATEGORY-WEB-TABLE. At activation list it as changed, add its landed `Cargo.toml` and `src/lib.rs` to the read scope, and bind the actual gateway, deployment and rank route. Keep the API transaction with CATEGORY-RANK-CORE. The waiver branch leaves the browser read-only and may need only the waiver record and a verification case.

- E1. Verify the prerequisite and amend the implementation packet before releasing the claim hold.

## Reuse

Reuse the core authorization, reorder transaction and catalog revision, and installed router principal. The native policy entry in `rust/plangraph-cli/src/keeper_policy.rs::run` is a reference for CLI contract placement.

## Tests

Executable closure tests will be bound in the activation amendment after the prerequisites land.

## Non-goals

Keep authentication changes gated on the operator's approved design and use the core category mutation.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Keep the implementation unclaimable until the verified owner paths and closure checks are bound in the card and tree. | judged: prerequisite path missing or authority pending / prerequisite landed and this card amended / owner route and affected tests in the amended packet |

Run the card check from the checkout root.

```sh
if true; then printf '%s\n' 'UNCLAIMABLE - CATEGORY-WEB-TABLE and router browser-save or waiver decision required' >&2; exit 1; fi
```
The failing readiness command is intentional. The activation amendment replaces this packet's scope and check with the verified implementation and production tests. With the D-id in scope, choose a single command and test set. Browser-write tests cover drag/keyboard, reload, authorization and catalog revision. Waiver tests check that the published table offers no reorder control and sends no writes.

The heldout check carries the same hold. At activation replace it with an independent regression for this card’s declared risks and require a named passing result.

## Open questions

- Q1. Should the page write category rank? Options are an authorized browser write with short-lived router grant and audited native transaction, or an explicit CLI-only waiver. Default is request a CLI-only waiver and keep the table read-only while the decision is pending.
- Q2. If browser writes are authorized, which approved service owns grant issuance and the page origin? Options are the existing authenticated operator gateway, or a separately approved native route deployed with Keeper. Default is reuse the existing gateway after the operator approves its exact route and configuration files.
