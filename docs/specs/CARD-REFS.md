# CARD-REFS

- plan_source. Supplied keeper digest for `plangraph:CARD-REFS` in batch sb19-1102. SHA-256 of the reviewed input dfecc035ed1e007e095b5deb2b453a260360bb493c36ccdb35a0d0dbf63f37ac
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. d2a53ba9c7618544482d359fa0282e30e2e5efe35231527f27a82f690c4eb602
- tree SHA-256. 7cf2a9e8e3f777ac843703ec4f30d869fdafbdcb9388e7a1eb8626ac7516dea2
- evidence_after_deploy. Record a report-only legacy scan, then a good and a refused READY transition with mirror revision and typed ref diagnostics.

## Objective

Validate card file, symbol, create and documentation references against an explicit repository mirror revision.

## Decision sources

**Claim status: UNCLAIMABLE.** Native Keeper define, edit, READY and batch paths required. The card stays out of READY until the owner lands the prerequisites and the packet is amended.

D-5080, D-5112, D-6549 and D-6677 assign repository pinning to REPO-MIRROR, context contract to CONTEXT-RESOLVER, and documentation coverage to PLAN-COVERAGE. Today `src/plangraph/planner/card.py::parse_card` normalizes path lists and `src/plangraph/planner/readiness.py::check_card` validates local scopes. This card extends those semantics for typed refs at the Keeper boundaries after a native integration path exists.

## State and ownership

Store the submitted spelling plus normalized ref kind and target, repository and base revision, AST fingerprint for the saved syntax, and resolution status. Plain files bind to the pinned blob. Symbol lookups use one tree-sitter definition and refuse ambiguity. A create ref in write_set proves absence of the target and existence of its parent directory or containing file on the base. Verify the new target after the run against its delivered revision. Document refs bind to a heading and optional key within that section in a tracked repository. Keep old cards report-only first. Failed ref resolution or an empty write set refuses READY for enrolled cards with the offending ref and revision.

## Call paths

Current writes run through `src/plangraph/keeper/store_cards.py:123` (card write transaction), `src/plangraph/keeper/store_create.py::_create` (single and batch definition), `src/plangraph/keeper/store_create.py::_edit` (edits) and `src/plangraph/keeper/store_card_updates.py::_set_state` (READY). `rust/plangraph-cli/src/keeper_define.rs::run` only sends a preview. Activate only after a deployed Rust mutation boundary covers all of these operations, including legacy import and batch. Resolve and persist refs inside that boundary, revalidate before spawn and compare delivered creates with the run’s actual head. Project refs to owning file paths for overlap checks.

- E1. Verify the prerequisite and amend the implementation packet before releasing the claim hold.

## Reuse

Use the public `rust/pg-ctx/src/mirror.rs::Mirror` pin and expose a typed resolver through pg-ctx. Implement AST lookup by extending `rust/pg-ctx/src/nav/syntax.rs::grammar` and sibling nav extraction inside their owning module. Existing crate-private syntax helpers need an owning public wrapper. Coordinate the resulting public resolver and exact transport with CONTEXT-RESOLVER. Keep persisted launch refs and spawn validation on the same resolver.

## Tests

Executable closure tests will be bound in the activation amendment after the prerequisites land.

## Non-goals

Keep launch-time text hydration and pack ordering in their dependent cards.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Keep the implementation unclaimable until the verified owner paths and closure checks are bound in the card and tree. | judged: prerequisite path missing or authority pending / prerequisite landed and this card amended / owner route and affected tests in the amended packet |

Run the card check from the checkout root.

```sh
if true; then printf '%s\n' 'UNCLAIMABLE - native Keeper define, edit, READY and batch paths required' >&2; exit 1; fi
```
The failing readiness command is intentional. The activation amendment replaces this packet's scope and check with the verified implementation and production tests. Restore mirror grammar and bad-ref fixtures, then prove real define, update, READY and batch rejection, legacy report-only lint, spawn refusal and post-run create verification.

The heldout check carries the same hold. At activation replace it with an independent regression for this card’s declared risks and require a named passing result.

## Open questions

- Q1. Where should atomic server hooks be installed? Options are the dependency-owned native card transaction and READY dispatcher, or a dedicated prerequisite port of the frozen card write boundary. Default is reuse the native transaction once it exists and amend this card with exact server paths before claim.
- Q2. For path-only and create references without an existing target AST, what fingerprint must be stored? Options are the containing syntax or parent tree identity with typed provenance, or a nullable AST field and separately stored base target identity. Default is typed containing identity for create and pinned blob identity for path-only, pending wire contract agreement.
